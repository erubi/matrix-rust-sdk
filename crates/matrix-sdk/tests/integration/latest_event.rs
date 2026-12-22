use assert_matches::assert_matches;
use matrix_sdk::{
    cross_process_lock::CrossProcessLockConfig,
    latest_events::LatestEventValue,
    linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
    store::StoreConfig,
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::event_cache::store::{EventCacheStore, MemoryStore};
use matrix_sdk_test::{TestRoom, User, async_test, event_factory::EventFactory};
use ruma::event_id;
use tokio::task::yield_now;

#[async_test]
async fn test_latest_event_is_recomputed_when_a_user_is_ignored() {
    let room_id = TestRoom::Default;
    let alice = User::Alice;
    let bob = User::Bob;
    let event_alice = event_id!("$ev0");
    let event_bob = event_id!("$ev1");
    let event_factory = EventFactory::new().default_room();

    // Fill the event cache with one event.
    let event_cache_store = MemoryStore::new();
    event_cache_store
        .handle_linked_chunk_updates(
            LinkedChunkId::Room(room_id.into()),
            vec![
                Update::NewItemsChunk { previous: None, new: ChunkIdentifier::new(0), next: None },
                Update::PushItems {
                    at: Position::new(ChunkIdentifier::new(0), 0),
                    items: vec![
                        event_factory.text_msg("A").sender(alice).event_id(event_alice).into(),
                        event_factory.text_msg("B").sender(bob).event_id(event_bob).into(),
                    ],
                },
            ],
        )
        .await
        .unwrap();

    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(move |builder| {
            builder.store_config(
                StoreConfig::new(CrossProcessLockConfig::MultiProcess {
                    holder_name: "foo".to_owned(),
                })
                .event_cache_store(event_cache_store),
            )
        })
        .build()
        .await;

    // Create the room.
    let _room = server.sync_default_joined_room(&client).await;

    // Listen to the latest event to get updates.
    let mut latest_event_stream = client
        .latest_events()
        .await
        .unwrap()
        .listen_and_subscribe_to_room(room_id.into())
        .await
        .unwrap()
        .unwrap();

    // In some configurations, this makes the test non-flaky.
    yield_now().await;

    // The latest event is the one from Bob.
    assert_matches!(
        latest_event_stream.next_now().await,
        LatestEventValue::Remote(event) => {
            assert_eq!(event.event_id(), Some(event_bob));
        }
    );

    // Let's ignore Bob now.
    server
        .mock_sync()
        .ok_and_run(&client, |sync_builder| {
            sync_builder.add_global_account_data(event_factory.ignored_user_list([bob.into()]));
        })
        .await;

    // In some configurations, this makes the test non-flaky.
    yield_now().await;

    // The latest event is reset to `None` because the room has been cleared.
    assert_matches!(latest_event_stream.next().await, Some(LatestEventValue::None));
}

/// The latest event of a room whose local event could not be sent, once the app
/// has been restarted.
#[cfg(feature = "sqlite")]
mod restart {
    use std::time::Duration;

    use matrix_sdk::{
        Client,
        latest_events::LatestEventValue,
        send_queue::{LocalEcho, LocalEchoContent, SendHandle},
        test_utils::mocks::MatrixMockServer,
    };
    use matrix_sdk_test::{JoinedRoomBuilder, async_test, event_factory::EventFactory};
    use ruma::{RoomId, events::room::message::RoomMessageEventContent, room_id, user_id};
    use tempfile::{TempDir, tempdir};
    use tokio::time::sleep;

    fn room() -> &'static RoomId {
        room_id!("!a:b.c")
    }

    async fn client(server: &MatrixMockServer, store: &TempDir) -> Client {
        let path = store.path().to_owned();
        server.client_builder().on_builder(|b| b.sqlite_store(path, None)).build().await
    }

    async fn latest(client: &Client) -> LatestEventValue {
        sleep(Duration::from_millis(300)).await;
        client.get_room(room()).unwrap().latest_event()
    }

    fn name(v: &LatestEventValue) -> &'static str {
        match v {
            LatestEventValue::None => "None",
            LatestEventValue::Remote(_) => "Remote",
            LatestEventValue::RemoteInvite { .. } => "Invite",
            LatestEventValue::LocalIsSending(_) => "Sending",
            LatestEventValue::LocalCannotBeSent(_) => "Failed",
            LatestEventValue::LocalHasBeenSent { .. } => "Sent",
        }
    }

    async fn receive(server: &MatrixMockServer, client: &Client, n: usize) {
        let f = EventFactory::new().room(room()).sender(user_id!("@bob:b.c"));
        let id = ruma::EventId::parse(format!("$in{n}")).unwrap();
        server
            .sync_room(
                client,
                JoinedRoomBuilder::new(room()).add_timeline_event(f.text_msg("hi").event_id(&id)),
            )
            .await;
    }

    /// A client whose only unsent message failed for good.
    async fn failed(server: &MatrixMockServer, store: &TempDir) -> Client {
        let client = client(server, store).await;
        let joined = server.sync_joined_room(&client, room()).await;
        client.latest_events().await.unwrap().listen_to_room(room()).await.unwrap();
        server.mock_room_state_encryption().plain().mount().await;
        receive(server, &client, 0).await;
        assert_eq!(name(&latest(&client).await), "Remote");
        let scope = server.mock_room_send().error_too_large().mount_as_scoped().await;
        joined.send_queue().send(RoomMessageEventContent::text_plain("mine").into()).await.unwrap();
        assert_eq!(name(&latest(&client).await), "Failed");
        drop(scope);
        client
    }

    async fn relaunch(server: &MatrixMockServer, store: &TempDir, old: Client) -> Client {
        drop(old);
        sleep(Duration::from_secs(1)).await;
        let client = client(server, store).await;
        client.latest_events().await.unwrap().listen_to_room(room()).await.unwrap();
        client.send_queue().respawn_tasks_for_rooms_with_unsent_requests().await;
        assert_eq!(name(&latest(&client).await), "Failed", "just after the relaunch");
        client
    }

    async fn handle(client: &Client) -> SendHandle {
        let (mut echoes, _) =
            client.get_room(room()).unwrap().send_queue().subscribe().await.unwrap();
        assert_eq!(echoes.len(), 1);
        let LocalEcho { content: LocalEchoContent::Event { send_handle, send_error, .. }, .. } =
            echoes.remove(0)
        else {
            panic!()
        };
        assert!(send_error.is_some());
        send_handle
    }

    #[async_test]
    async fn test_failed_stays_after_relaunch() {
        let (server, store) = (MatrixMockServer::new().await, tempdir().unwrap());
        let client = failed(&server, &store).await;
        let client = relaunch(&server, &store, client).await;
        receive(&server, &client, 1).await;
        assert_eq!(name(&latest(&client).await), "Failed");
    }

    #[async_test]
    async fn test_retry_after_relaunch_shows_sending() {
        let (server, store) = (MatrixMockServer::new().await, tempdir().unwrap());
        let client = failed(&server, &store).await;
        let client = relaunch(&server, &store, client).await;
        receive(&server, &client, 1).await;
        server
            .mock_room_send()
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(2))
                    .set_body_json(serde_json::json!({ "event_id": "$mine" })),
            )
            .mount()
            .await;
        handle(&client).await.unwedge().await.unwrap();
        assert_eq!(name(&latest(&client).await), "Sending");
        sleep(Duration::from_secs(3)).await;
        let sent = latest(&client).await;
        assert_eq!(sent.event_id().unwrap().as_str(), "$mine", "{}", name(&sent));
    }

    #[async_test]
    async fn test_delete_after_relaunch_shows_received() {
        let (server, store) = (MatrixMockServer::new().await, tempdir().unwrap());
        let client = failed(&server, &store).await;
        let client = relaunch(&server, &store, client).await;
        receive(&server, &client, 1).await;
        assert!(handle(&client).await.abort().await.unwrap());
        assert_eq!(name(&latest(&client).await), "Remote");
    }
}

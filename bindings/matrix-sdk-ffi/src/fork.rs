//! Bindings that only this fork has. They're kept out of upstream's files to
//! avoid conflicts when updating. See FORK.md.

use anyhow::{Context as _, anyhow};
use matrix_sdk::encryption::recovery;
use ruma::{
    OwnedDeviceId,
    api::client::uiaa::{self, Password},
};

use crate::{client::Client, encryption::Encryption, error::ClientError};

/// A registered device of the authenticated account. Missing crypto evidence
/// is distinct from a device known to lack the owner's signature.
#[derive(uniffi::Record)]
pub struct OwnDeviceInfo {
    device_id: String,
    last_seen_ms: Option<u64>,
    signed_by_owner: Option<bool>,
}

#[matrix_sdk_ffi_macros::export]
impl Client {
    /// Join registrations to locally verified signatures. Refresh the account's
    /// keys once per inventory, never once per device. Retain registrations
    /// without claiming trust when the key query or store is unavailable.
    pub async fn own_device_inventory(&self) -> Result<Vec<OwnDeviceInfo>, ClientError> {
        let user = self.inner.user_id().context("No user ID found")?;
        let encryption = self.inner.encryption();
        let registrations = self.inner.devices().await?.devices;
        let keys = match encryption.request_user_identity(user).await {
            Ok(Some(_)) => encryption.get_user_devices(user).await.ok(),
            _ => None,
        };
        Ok(registrations
            .into_iter()
            .map(|device| OwnDeviceInfo {
                signed_by_owner: keys
                    .as_ref()
                    .and_then(|keys| keys.get(&device.device_id))
                    .map(|key| key.is_cross_signed_by_owner()),
                last_seen_ms: device.last_seen_ts.map(|timestamp| timestamp.0.into()),
                device_id: device.device_id.to_string(),
            })
            .collect())
    }

    /// Remove one other device via the homeserver's password UIA flow.
    pub async fn remove_other_device(
        &self,
        device_id: String,
        password: String,
    ) -> Result<(), ClientError> {
        if device_id.is_empty() || device_id == self.device_id()? {
            return Err(anyhow!("Expected another device").into());
        }
        let user = self.inner.user_id().context("No user ID found")?;
        let targets = [OwnedDeviceId::from(device_id)];
        let Err(error) = self.inner.delete_devices(&targets, None).await else {
            return Ok(());
        };
        let Some(session) = error.as_uiaa_response().and_then(|info| {
            if !info.flows.iter().any(|flow| flow.stages == [uiaa::AuthType::Password]) {
                return None;
            }
            info.session.clone().filter(|id| !id.is_empty())
        }) else {
            return Err(error.into());
        };
        let mut auth = Password::new(user.to_owned().into(), password);
        auth.session = Some(session);
        self.inner.delete_devices(&targets, Some(uiaa::AuthData::Password(auth))).await?;
        Ok(())
    }
}

#[matrix_sdk_ffi_macros::export]
impl Encryption {
    /// The default secret storage key ID from local sync, if set.
    pub async fn synced_default_key_id(&self) -> Result<Option<String>, ClientError> {
        Ok(self.inner.recovery().synced_default_key_id().await?)
    }

    /// Check the synced export of cross-signing secrets and the backup key.
    /// This neither decrypts secrets nor changes the backup.
    pub async fn secret_storage_status(
        &self,
    ) -> Result<recovery::SecretStorageStatus, ClientError> {
        Ok(self.inner.recovery().secret_storage_status().await?)
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_common::cross_process_lock::CrossProcessLockConfig;
    use matrix_sdk_test::test_json::keys_query_sets::VerificationViolationTestData as Data;
    use ruma::api::MatrixVersion;
    use serde_json::json;

    use crate::client::Client;

    #[tokio::test]
    async fn own_device_inventory_distinguishes_signatures_from_missing_keys() {
        let server = MatrixMockServer::new().await;
        let sdk = server
            .client_builder()
            .server_versions(vec![MatrixVersion::V1_13])
            .logged_in_with_token("test".into(), Data::own_id().to_owned(), "PHONE".into())
            .on_builder(|b| b.cross_process_store_config(CrossProcessLockConfig::SingleProcess))
            .build()
            .await;
        let client = Client::new(sdk, None, None, None).await.unwrap();
        let mut keys = Data::own_keys_query_response_1();
        keys.device_keys.insert(
            Data::own_id().to_owned(),
            [Data::own_signed_device_keys(), Data::own_unsigned_device_keys()].into(),
        );
        server
            .mock_query_keys()
            .expect_access_token("test")
            .ok_json(json!({
                "device_keys": keys.device_keys,
                "master_keys": keys.master_keys,
                "self_signing_keys": keys.self_signing_keys,
                "user_signing_keys": keys.user_signing_keys,
            }))
            .mount()
            .await;
        server
            .mock_devices()
            .expect_access_token("test")
            .ok_json(json!({"devices": [
                {"device_id": Data::own_signed_device_id()},
                {"device_id": Data::own_unsigned_device_id()},
                {"device_id": "MISSING"},
            ]}))
            .mount()
            .await;
        let devices = client.own_device_inventory().await.unwrap();
        assert_eq!(devices[0].signed_by_owner, Some(true));
        assert_eq!(devices[1].signed_by_owner, Some(false));
        assert_eq!(devices[2].signed_by_owner, None);
        assert_eq!(devices[2].last_seen_ms, None);
    }

    #[tokio::test]
    async fn own_device_inventory_preserves_unknown_signatures() {
        let server = MatrixMockServer::new().await;
        let client = ffi_client(&server).await;
        server.mock_devices().ok().expect(1).mount().await;
        server.mock_query_keys().error_unrecognized().expect(1).mount().await;
        let devices = client.own_device_inventory().await.unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].device_id, "BNYQQWUMXO");
        assert_eq!(devices[0].last_seen_ms, Some(1596117733037));
        assert!(devices.iter().all(|d| d.signed_by_owner.is_none()));
    }

    #[tokio::test]
    async fn own_device_removal_binds_both_requests_to_one_other_device() {
        let server = MatrixMockServer::new().await;
        let client = ffi_client(&server).await;
        let current = client.device_id().unwrap();
        assert!(client.remove_other_device(current, "unused".into()).await.is_err());
        server
            .mock_delete_devices()
            .body_json(json!({"devices": ["OTHER"]}))
            .error_uiaa_password()
            .expect(1)
            .mount()
            .await;
        server
            .mock_delete_devices()
            .body_matches_partial_json(json!({
                "devices": ["OTHER"],
                "auth": {
                    "type": "m.login.password",
                    "identifier": {"type": "m.id.user", "user": client.user_id().unwrap()},
                    "password": "test-approval",
                    "session": "oFIJVvtEOCKmRUTYKTYIIPHL"
                }
            }))
            .ok()
            .expect(1)
            .mount()
            .await;
        client.remove_other_device("OTHER".into(), "test-approval".into()).await.unwrap();
    }

    async fn ffi_client(server: &MatrixMockServer) -> Client {
        let sdk_client = server
            .client_builder()
            .server_versions(vec![MatrixVersion::V1_13])
            .on_builder(|builder| {
                builder.cross_process_store_config(CrossProcessLockConfig::SingleProcess)
            })
            .build()
            .await;

        Client::new(sdk_client, None, None, None).await.unwrap()
    }
}

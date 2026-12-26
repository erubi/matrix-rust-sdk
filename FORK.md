# About this fork

This fork carries a few changes to the
[Matrix Rust SDK](https://github.com/matrix-org/matrix-rust-sdk) that our iOS
app needs. The app uses them through
[our Swift package](https://github.com/erubi/matrix-rust-components-swift).

## How it's organized

Each upstream version we build on has its own branch, `fork/<version>`. It
starts at an upstream commit, and our changes sit on top as one commit each.
The newest one is the repository's default branch. `main` is a plain copy of
upstream, so never commit to it.

The commands here use `upstream` as the remote for `matrix-org/matrix-rust-sdk`
and `origin` for this fork. To see everything we carry:

```shell
git log --oneline $(git merge-base upstream/main fork/26.12.22)..fork/26.12.22
```

- Work on the newest `fork/*` branch. Never merge upstream into it: a new
  version gets a new branch.
- Squash pull requests. A follow-up to an earlier change stays its own commit
  until the next update, which folds it in.
- Keep old branches. Published releases were built from them.

| Branch | Upstream commit | Releases |
| --- | --- | --- |
| `fork/26.12.22` | `0b5a3e131` | `26.12.22-fork.2` behaves the same. It was built from `ba19625d8` before this branch existed |

## What we carry

| Change | Why we need it | Tests | Drop it when |
| --- | --- | --- | --- |
| Expose `UserIdentity::verify` | Marking a contact verified after comparing a safety number | None here | The bindings expose it |
| Own-device signatures, targeted verification and single-device removal | The list of signed-in devices, approving one and removing one | `own_device_*` in `bindings/matrix-sdk-ffi/src/fork.rs`. Targeted verification has none here | The bindings offer all three |
| Synced secret storage status and default key resets | Telling whether message history can be recovered | `test_secret_storage_status_tracks_synced_recipients` | The bindings report it |
| Time of a room's latest message | Ordering conversations, and noticing messages that can't be read yet | `test_latest_message_timestamp*`, `test_remote_edit_has_the_timestamp_of_the_original_message` | `RoomInfo` has an equivalent |
| Check an edit's own encryption | An unencrypted edit of an encrypted message must not become the room's latest message | `test_remote_edit_of_an_encrypted_event_must_be_encrypted` | Fixed upstream |
| Erase a redacted latest event | Deleted messages must not stay in the conversation list | `test_remote_erases_a_redacted_*` | Fixed upstream |
| Restore unsent messages as the latest event | The conversation list keeps showing a failed message after a relaunch | `test_restore_local`, `*_after_relaunch*`, `test_sync_registers_a_room_with_a_queued_local_event` | Fixed upstream |
| Start the runtime without printing | A failed print panics, which ended the app when it outlived Xcode's console | `test_runtimes_start_without_stderr` | Fixed upstream |

Our own bindings go in `bindings/matrix-sdk-ffi/src/fork.rs`. The exceptions are
`verify` and `request_own_device_verification`, which need private fields of the
types they extend, and `latest_message_timestamp`, which is a field of
`RoomInfo`.

The four changes to the latest event are in the SDK's core latest event code, so
review them most carefully when upstream changes `crates/matrix-sdk/src/latest_events`.

Sync holds the state store lock while it registers rooms for their latest
events. Nothing it waits for there may save room info, which takes the same
lock. Breaking this rule froze sync in `26.12.22-fork.1`.

## Adding a change

1. Check that the app can't do it with the SDK as it is.
2. Make it one commit, with a test that fails without it.
3. Put new bindings in `fork.rs`, and other new code in its own file when that's
   possible, since upstream changes the existing ones often.
4. Add a row to the table above.

## Syncing `main`

Sync `main` whenever you like. Updates start from upstream directly, so it
doesn't matter if `main` is behind.

```shell
git fetch upstream main
git push origin upstream/main:main
```

This needs no force. If the push is rejected, `main` has commits it shouldn't.
GitHub's **Sync fork** > **Update branch** does the same with `main` selected.
Never choose **Discard commits** on a `fork/*` branch, since it removes our
changes. `gh repo sync` fails when upstream has changed a workflow, unless its
token has the `workflow` scope.

## Updating to a new upstream version

Update about monthly, when we need something new, or right away for a security
fix. Smaller steps have fewer conflicts.

1. Pick an upstream commit. One that
   [Element's Swift package](https://github.com/element-hq/matrix-rust-components-swift/releases)
   was built from has also been used in Element X.
2. Start the new branch there and reapply our commits:

   ```shell
   git fetch upstream
   git switch --no-track -c fork/<new> <upstream commit>
   git cherry-pick <old upstream commit>..fork/<old>
   ```

3. Skip any change upstream now has, with `git cherry-pick --skip`, and fold
   follow-up commits into the change they belong to. Each commit must compile
   on its own.
4. Compare our changes before and after, and look at every difference:

   ```shell
   git range-diff <old upstream commit>..fork/<old> <upstream commit>..fork/<new>
   ```

5. Update the tables above and push the branch. The **Fork tests** workflow must
   pass. Disable any workflow upstream has added, under **Actions**.
6. Publish a release from the Swift package, as its README describes.
7. Make the new branch the default in the repository's settings, so links to
   this guide open the current one.
8. In the app, pin the new version exactly and run its messaging tests,
   including the interop test between web and iOS, before merging. If anything
   fails, the app stays on the version it has.

## Continuous integration

`.github/workflows/fork.yml` tests the crates we change. The workflows we
inherited are disabled in the repository's settings rather than deleted, so
their files never conflict.

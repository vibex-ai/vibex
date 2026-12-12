# Desktop Application Updates

Vibex desktop discovers signed releases from GitHub, downloads a package for
the current installation source, verifies it, and delegates installation to the
appropriate platform mechanism. `DesktopRuntime` owns update state; GPUI is a
subscriber and command surface.

## Scope And Ownership

- `crates/app-update` owns release discovery, manifest trust, artifact download,
  verification, installation dispatch, retry timing, and the state machine.
- `crates/desktop-runtime` owns the one production `AppUpdateService`, its
  automatic-check task, and pre-nightly SQLite backup creation.
- `apps/desktop` subscribes to snapshots and requests check, download, install,
  channel-switch, and restart actions. It does not fetch or verify release data
  itself.
- Mobile clients and Relay never modify the desktop installation. Store-managed
  mobile updates remain platform-owned; direct Android APK installs reuse the
  signed download/verify flow and hand the staged package to the platform
  installer bridge (`InstallationKind::AndroidApk`).

## Signed Release Contract

Each supported GitHub Release publishes these assets together:

```text
vibex-<version>-<os>-<arch>-<package>.<extension>
vibex-update.json
vibex-update.json.sig
vibex-release-notes.md
```

The Ed25519 signature covers the exact `vibex-update.json` bytes. Release CI
holds `VIBEX_UPDATE_SIGNING_KEY`; desktop release builds contain only
`VIBEX_UPDATE_PUBLIC_KEY`. The manifest generator must verify its output and
confirm that the signing key derives the public key embedded by the build.

`vibex-release-notes.md` is copied from the tagged commit's
`docs/operations/release-notes-v<version>.md`, and the publish job fails the
release when that document is missing, carries no `## English` section, or no
longer has a real body in either language. It is informational: the manifest
signature does not cover it, and it never influences update decisions.

The public release page is composed from that same document, so the notes the
About page renders and the notes a browser reads cannot disagree:

- English, then the Chinese section, verbatim from the document;
- a Downloads table naming every desktop and server artifact the run published,
  plus the mobile packages, linked through the verified tag;
- the English `New Contributors` credit GitHub derives from the pull requests in
  the release range, or the commit log of that range when it carries none, and
  the `Full Changelog` comparison link.

The page carries no per-change list. A release spans several hundred commits, so
a `What's Changed` list is longer than everything a reader came for, and the
notes above it already say what changed. The composer drops that section even
when GitHub generates it.

The Downloads table is presentation only. Artifact trust stays with the signed
manifest, and the page is rebuilt from the published asset list on every run
rather than stored in the repository.

The signed manifest binds:

- schema and minimum updater version;
- channel (`stable`, `rc`, `preview`, or `nightly`), SemVer version, tag,
  publication time, and release-notes URL;
- artifact OS, architecture, package type, install mode, exact GitHub Release
  URL, byte length, SHA-256, and optional SHA-512;
- optional `server_artifacts` entries (OS, architecture, URL, byte length,
  SHA-256) for headless runtime binaries installed over SSH.

Before JSON parsing can establish trusted fields, verify the signature over the
bounded raw response. Reject an invalid signature, unsupported schema, channel
mismatch, inconsistent `v<version>` tag, downgrade/equal version, invalid digest,
or URL outside the exact repository/tag boundary for the channel:

- `UpdateChannel::Stable`, `UpdateChannel::Rc`, and `UpdateChannel::Preview`
  are bound strictly to `vibex-ai/vibex`.
- `UpdateChannel::Nightly` is bound strictly to `vibex-ai/vibex-nightly`.

Channel version rules:

- `Stable` builds accept versions without prerelease identifiers.
- `Rc` and `Preview` builds accept only `rc.*` and `preview.*` versions
  respectively.
- `Nightly` accepts only valid Vibex nightly SemVer prereleases of the exact
  form `X.Y.Z-nightly.<seq>.<YYYYMMDD>` with `1 <= seq <= 99` and an 8-digit
  date.

A channel never falls through to another channel during manifest verification.

## Nightly Channel Opt-In And Return To Stable

- Preview and RC builds remain locked to their isolated channels and ignore
  channel-switching preferences.
- Stable builds support an explicit `UpdateChannelPreference` (`Stable` |
  `Nightly`) opt-in:
  - When `update_channel` is `None`, the active channel follows the installed
    binary (`UpdateChannel::Nightly` when running a `-nightly.` build,
    otherwise `UpdateChannel::Stable`).
  - Opting into `Nightly` from `Stable` triggers an automatic pre-nightly
    SQLite backup via `DesktopRuntime::create_pre_nightly_backup()` under
    `<home_dir>/backups/pre-nightly-<timestamp>-<version>` (pruning older
    backups to retain the latest 3), switches `AppUpdateService::set_channel` to
    `UpdateChannel::Nightly`, and requests a fresh check.
  - Opting back into `Stable` switches `AppUpdateService::set_channel` to
    `UpdateChannel::Stable` for a smooth return to the next Stable release
    without losing the isolated home or requiring manual reconfiguration.
- `AppUpdateService::set_channel` resets non-active states (such as `Available`,
  `Staged`, or `Error`) back to `Idle` while preserving in-progress
  `Downloading`, `Verifying`, `Installing`, or `RestartRequired` transitions.

## Discovery And Download

- For `Stable` and `Nightly`, probe the `releases/latest` redirect on the
  channel's repository (`vibex-ai/vibex` or `vibex-ai/vibex-nightly`) directly
  without consuming unauthenticated GitHub API quota or depending on the
  10-entry Atom feed window; fall back to the channel's official GitHub Releases
  Atom feed and select the highest SemVer accepted by the channel.
- Reuse `ETag` and `Last-Modified`; bound feed, manifest, and signature bodies.
- Permit HTTPS redirects only within the reviewed GitHub asset hosts and cap
  redirect depth.
- Match artifacts by normalized OS, architecture, and detected package source.
- Stream into a `.part` file below the runtime update directory. Never write
  into a project, settings, database, or credential directory.
- Keep a `.part` file across retryable failures and resume it with a ranged
  request; a non-retryable failure drops it. When the server answers a ranged
  request with the whole artifact, restart from zero instead of appending a
  second copy. The signed size and hash check still decide whether the
  assembled file is trustworthy.
- Bound the stream by the signed size, sync it, then independently re-read and
  verify size plus every signed hash before renaming it to a staged package.
- Bound the HTTP client with a connect budget and a per-read stall budget, but
  never a total request deadline. A total deadline covers the response body as
  well and cancels a healthy artifact download mid-transfer; a package is large
  enough that it can take minutes on a slow link. Give the small discovery
  documents (feed, manifest, signature) a wall-clock deadline at the call
  sites instead.
- Coalesce identical operations. Progress snapshots are throttled so network
  chunk size cannot flood the UI subscriber.
- Fetch release notes from the same verified tag (against the channel's
  repository boundary), under a bounded size and a shorter timeout. A missing,
  oversized, non-UTF-8, or failed document leaves the release without notes; it
  must never fail or stall a check.
- A check that finds no newer release also fetches the notes published for the
  installed version and keeps them on the snapshot. Notes for a published tag
  never change, so the first successful fetch is reused for the process; a
  missing document is retried by the next check instead of cached as absent.
- Build every release asset URL from the verified tag and channel repository,
  never from an unverified URL the manifest supplies. Reject tags that could
  escape the release download path.

## State And Scheduling

Snapshots contain a monotonically increasing `seq` and one of:

```text
Idle -> Checking -> Available -> Downloading -> Verifying -> Staged
     -> Installing -> RestartRequired
Unsupported
Error
```

The UI subscribes before reading the current watch value and rejects snapshots
older than its current `seq`. Automatic checks do not replace a downloading,
verifying, staged, installing, or restart-required state.

The first automatic check waits 30 seconds. `Stable` checks run about every six
hours; `Rc`, `Preview`, and `Nightly` checks run about every two hours
(`PRERELEASE_CHECK_INTERVAL`). Successful intervals use small jitter. Retryable
automatic failures back off through 15 minutes, 30 minutes, one hour, then six
hours. Automatic failures remain in diagnostic state without user interruption;
manual failures publish a typed visible error.

## Installation And Recovery

`InstallationKind` classifies the current installation as `AppImage`, `Deb`,
`Rpm`, `Flatpak`, `ExternalPackage`, `MacApp`, `MacAppStore`,
`WindowsInstaller`, `WindowsStore`, `AndroidApk`, or `Unmanaged`:

- AppImage updates copy the verified artifact beside the current AppImage,
  preserve permissions, sync it, retain one fixed-name backup, write a bounded
  recovery marker, then atomically rename the replacement over the target.
- Marker paths must exactly match paths derived from the detected installation;
  marker content cannot redirect cleanup to another file.
- A new version's first startup removes its backup and marker. If startup finds
  an incomplete pre-replacement marker and a missing target, it restores the
  backup before continuing.
- Debian/RPM packages and native macOS/Windows installers are launched through
  the visible system installer path after verification. The updater never
  silently writes privileged system locations.
- `InstallationKind::AndroidApk` covers directly installed Android APKs: Vibex
  downloads and verifies the signed APK and hands the staged file to the
  platform bridge so the Android system package installer owns the replacement.
- `InstallationKind::ExternalPackage` covers system or third-party package
  managers whose updates live outside Vibex's own release installers (such as
  Arch/AUR `pacman` or `/nix/store` Nix installations). Store, Flatpak, and
  `ExternalPackage` installations remain `Unsupported` for self-install and
  present the verified release page or package-manager path.
- Restart helpers wait for the current process to exit before launching the
  replacement. User data is never rolled back with application binaries.

## Desktop Presentation

- About shows current version/channel and every updater state with its valid
  next action.
- Opening About requests a check when the state is idle or failed, throttled so
  switching sections cannot start one check per visit. A build without a
  verification key reports that checks are unavailable instead of retrying.
- A known release shows its version, publication time, download size, and the
  localized release notes as rendered Markdown. Notes selection resolves the
  interface language, falling back to the generic Chinese section and then to
  English; a release without notes keeps the signed release page as its link.
- With nothing newer available the same card shows the notes published for the
  installed version, and shows nothing when that release predates the notes
  asset. The card therefore always answers "what am I running or about to run".
- A known release shows a title-bar arrow before mobile pairing. The arrow
  toggles a rounded panel anchored below it; the panel stays open until the
  user closes it, and a newly discovered version opens it again.
- The panel renders the current state: download progress through the component
  progress bar, then the install action. An already staged release skips the
  progress and offers install directly. Its footer opens About and scrolls to
  the update card, which carries the full release notes.
- With `auto_update` on, discovery starts the download without a prompt, and a
  staged release is installed on quit when the user did not install it. With
  automatic updates off, the panel offers the update and waits for
  confirmation. With both `auto_update` and `show_update_prompts` off, a
  discovered release stays silent.
- Persist `show_update_prompts`, `auto_update`, and
  `update_channel: Option<UpdateChannelPreference>` only in bounded desktop UI
  state (`DesktopBehaviorUiState`); they are not Relay data. Disabling prompts
  does not disable background checks, and the panel's open state is
  session-local.
- `show_update_prompts` and `auto_update` default to on, and their
  `#[serde(default)]` resolves to the same value, so a state file written before
  either field existed decodes to the shipped default rather than to the old off
  answer. `update_channel` defaults to `None` (follow the installed binary).
  Keep the default functions and the `Default` impl in step; a test pins the
  fresh state, the legacy state, and an explicit user opt-out separately,
  because only the last one may store `false`.

## Error And Logging Rules

Updater errors use stable `app_update_*` codes, bounded user-facing messages,
and an explicit retryable flag. Never expose request headers, signing material,
local paths, or raw HTTP errors. Recovery cleanup failures are structured
warnings and do not prevent desktop startup.

## Required Verification

```text
cargo test -p vibex-app-update --locked
cargo test -p vibex-desktop-model --locked
cargo check -p vibex-desktop --locked
cargo clippy -p vibex-app-update --all-targets --locked -- -D warnings
```

Tests cover signature tampering, channel and repository-boundary URL rejection
(including `vibex-ai/vibex` vs `vibex-ai/vibex-nightly`), nightly version
validation, channel switching, feed selection, download hash rejection,
monotonic state, staged-state preservation, AppImage backup cleanup/recovery,
marker path validation, `ExternalPackage` (AUR/Nix) and `AndroidApk` detection,
ranged resume and restart, partial-file retention across retryable failures, and
the discovery deadline. Release workflow changes also run `pnpm check:release`
and must declare only artifacts the workflow actually builds.

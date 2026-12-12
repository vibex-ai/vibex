//! The phone's release check, and the way into an install.
//!
//! The phone ships outside the store channels, so the only release it can
//! install is the Android package GitHub publishes. This module asks the
//! release feed once at launch and again whenever the app returns to the
//! foreground — no more often than a few hours apart — and keeps the answer
//! in one signal the screens read: the connection page turns it into the
//! green block beside Settings, and the drawer turns it into the same block
//! beside its own Settings button.
//!
//! Why a queue and not a callback: the package is downloaded and installed
//! by the platform host, which this view crate cannot reach. The app's
//! poller moves the accepted URL across, the same way it already moves a
//! scanned code or a camera photo.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use nsh_base::{ButtonElement, button};
use nsh_core::{element::HttpRequest, platform::Lifecycle, prelude::*};

use crate::{copy, theme};

/// Official release manifest served directly from GitHub Releases without
/// consuming the unauthenticated `api.github.com` 60 req/hr quota.
const RELEASES_MANIFEST: &str =
    "https://github.com/vibex-ai/vibex/releases/latest/download/vibex-update.json";
/// Fallback GitHub Releases API endpoint when a release does not publish
/// `vibex-update.json`.
const RELEASES_API: &str = "https://api.github.com/repos/vibex-ai/vibex/releases/latest";
/// Where a release with no package this phone can install is read about.
const RELEASES_PAGE: &str = "https://github.com/vibex-ai/vibex/releases";
/// Exact URL prefix every trusted Android release package must sit beneath.
const RELEASES_DOWNLOAD_PREFIX: &str = "https://github.com/vibex-ai/vibex/releases/download/";
/// Nightly release manifest served from the dedicated nightly repository.
const NIGHTLY_RELEASES_MANIFEST: &str =
    "https://github.com/vibex-ai/vibex-nightly/releases/latest/download/vibex-update.json";
/// Fallback Nightly Releases API endpoint.
const NIGHTLY_RELEASES_API: &str =
    "https://api.github.com/repos/vibex-ai/vibex-nightly/releases/latest";
/// Nightly releases page.
const NIGHTLY_RELEASES_PAGE: &str = "https://github.com/vibex-ai/vibex-nightly/releases";
/// Exact URL prefix every trusted Nightly Android release package must sit beneath.
const NIGHTLY_RELEASES_DOWNLOAD_PREFIX: &str =
    "https://github.com/vibex-ai/vibex-nightly/releases/download/";
/// How long an answer is trusted before the app asks again.
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// How long after a failed check the app may ask again, so a phone that
/// launched without a network does not wait the full interval.
const RETRY_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// How long after handing an APK URL to the host before a repeat tap is
/// accepted again, so an accidental double-tap does not queue two downloads
/// while a user who cancelled the installer can still retry.
const INSTALL_COOLDOWN: Duration = Duration::from_secs(5);
/// GitHub's release API answers a request that does not say who makes it
/// with a refusal.
const USER_AGENT: &str = concat!("Vibex/", env!("CARGO_PKG_VERSION"), " (mobile)");

/// Mobile release update channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateChannel {
    #[default]
    Stable,
    Nightly,
}

impl UpdateChannel {
    pub fn from_storage(value: &str) -> Option<Self> {
        match value.trim() {
            "stable" => Some(Self::Stable),
            "nightly" => Some(Self::Nightly),
            _ => None,
        }
    }

    pub const fn to_storage(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }

    pub fn default_for_version(version: &str) -> Self {
        if version.contains("-nightly.") {
            Self::Nightly
        } else {
            Self::Stable
        }
    }

    pub const fn manifest_url(self) -> &'static str {
        match self {
            Self::Stable => RELEASES_MANIFEST,
            Self::Nightly => NIGHTLY_RELEASES_MANIFEST,
        }
    }

    pub const fn releases_api_url(self) -> &'static str {
        match self {
            Self::Stable => RELEASES_API,
            Self::Nightly => NIGHTLY_RELEASES_API,
        }
    }

    pub const fn releases_page_url(self) -> &'static str {
        match self {
            Self::Stable => RELEASES_PAGE,
            Self::Nightly => NIGHTLY_RELEASES_PAGE,
        }
    }

    pub const fn download_prefix(self) -> &'static str {
        match self {
            Self::Stable => RELEASES_DOWNLOAD_PREFIX,
            Self::Nightly => NIGHTLY_RELEASES_DOWNLOAD_PREFIX,
        }
    }
}

/// Active mobile update channel.
pub fn channel() -> Signal<UpdateChannel> {
    global::<UpdateChannel>()
}

/// Switches the active update channel and clears cached availability.
pub fn set_channel(next: UpdateChannel) {
    let current = channel();
    if current.get_untracked() != next {
        current.set(next);
        NEXT_CHECK_MS.with(|cell| cell.set(0));
        HANDED_OFF.with(|slot| *slot.borrow_mut() = None);
        status().set(Availability::Unknown);
    }
}

/// Releases page URL for the currently selected update channel.
pub fn releases_page() -> &'static str {
    channel().get_untracked().releases_page_url()
}

/// What the last check said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Availability {
    /// No answer yet: the first check of this launch has not finished.
    #[default]
    Unknown,
    /// A check is in flight.
    Checking,
    /// The newest release is the build this phone runs.
    Current,
    /// A newer release exists. `download` is its Android package when the
    /// release carries one; the iOS artifacts are not an install the phone
    /// can perform.
    Available {
        version: String,
        download: Option<String>,
    },
    /// The feed could not be read: why, when the platform said.
    Failed(Option<String>),
}

/// The surface's answer, read by every screen that offers the update.
pub fn status() -> Signal<Availability> {
    global::<Availability>()
}

/// Whether a newer release is known.
pub fn available() -> bool {
    matches!(status().get(), Availability::Available { .. })
}

/// The newer release's Android package, when the release has one and this
/// platform can install it.
pub fn download() -> Option<String> {
    match status().get() {
        Availability::Available { download, .. } => platform_download(download),
        _ => None,
    }
}

/// The line the About page shows under its check row; empty before a check.
pub fn message() -> SharedString {
    match status().get() {
        Availability::Unknown => SharedString::default(),
        Availability::Checking => copy::text("Checking…", "检查中…", "檢查中…").into(),
        Availability::Current => copy::text("Up to date", "已是最新版本", "已是最新版本").into(),
        Availability::Available { version, .. } => format!(
            "{}v{version}",
            copy::text("Available: ", "可更新到：", "可更新至：")
        )
        .into(),
        Availability::Failed(Some(reason)) => format!(
            "{}: {reason}",
            copy::text("Update check failed", "检查更新失败", "檢查更新失敗")
        )
        .into(),
        Availability::Failed(None) => {
            copy::text("Update check failed", "检查更新失败", "檢查更新失敗").into()
        }
    }
}

/// Asks the release feed now, unless a request is already on its way.
///
/// Safe to call from a press handler or an effect: the request runs under a
/// detached owner, so leaving the page that asked does not abandon it.
pub fn refresh() {
    refresh_inner(true);
}

fn refresh_inner(explicit: bool) {
    if CHECKING.replace(true) {
        return;
    }
    let active_channel = channel().get_untracked();
    let state = status();
    let previous = state.get_untracked();
    if explicit || !matches!(previous, Availability::Available { .. }) {
        state.set(Availability::Checking);
    }
    Owner::detached().run(move || {
        drop(spawn(async move {
            let next = ask_release_feed(active_channel).await;
            let wait = if matches!(next, Availability::Failed(_)) {
                RETRY_INTERVAL
            } else {
                CHECK_INTERVAL
            };
            NEXT_CHECK_MS.with(|cell| cell.set(now_ms() + wait.as_millis() as u64));
            CHECKING.set(false);
            if channel().get_untracked() != active_channel {
                return;
            }
            if !explicit
                && matches!(next, Availability::Failed(_))
                && matches!(previous, Availability::Available { .. })
            {
                state.set(previous);
            } else {
                state.set(next);
            }
        }));
    });
}

/// Starts the automatic check: once now, then each time the app returns to
/// the foreground, no more often than [`CHECK_INTERVAL`]. The app calls this
/// once, while it builds its root.
pub fn watch() {
    refresh_if_stale();
    effect(move || {
        if lifecycle() == Lifecycle::Active {
            refresh_if_stale();
        }
    });
}

/// Installs the newer release the reader asked for. A release with no
/// package this phone can install (iOS) opens the release page instead.
pub fn install() {
    let Availability::Available { version, download } = status().get_untracked() else {
        return;
    };
    let Some(url) = platform_download(download) else {
        open_releases();
        return;
    };
    // Avoid double-queueing the same APK download on a rapid double-tap,
    // while still allowing a retry if the user cancelled the system installer.
    let now = now_ms();
    let cooling_down = HANDED_OFF.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|(last_version, until)| last_version == &version && now < *until)
    });
    if cooling_down {
        return;
    }
    HANDED_OFF.with(|slot| {
        *slot.borrow_mut() = Some((version, now + INSTALL_COOLDOWN.as_millis() as u64));
    });
    PENDING_INSTALL.with(|slot| *slot.borrow_mut() = Some(url));
    crate::motion::tick();
}

/// Takes the release waiting for the platform host, once the reader chose
/// to install one. The app's poller drains this into its install request.
pub fn take_install() -> Option<String> {
    PENDING_INSTALL.with(|slot| slot.borrow_mut().take())
}

/// The update's round block on the connection page, to the left of the
/// settings block: drawn only once a newer release is known.
pub fn floating_button() -> impl IntoElement {
    when(available, || control(true))
}

/// The same block in the drawer's foot, to the left of its settings block.
pub fn drawer_button() -> impl IntoElement {
    when(available, || control(false))
}

fn control(floating: bool) -> ButtonElement {
    let block = button()
        .accessibility_label(copy::text("Install update", "安装更新", "安裝更新"))
        .on_press(install)
        .size(px(theme::TOUCH_TARGET))
        .flex_shrink_0()
        .rounded_full()
        .bg(theme::accent_success)
        .items_center()
        .justify_center()
        .active(|style| style.opacity(0.6))
        .child(
            svg(icon!("arrow-up"))
                .size(px(theme::ICON_MD))
                .text_color(theme::background),
        );
    if floating { block.shadow_xs() } else { block }
}

fn platform_download(download: Option<String>) -> Option<String> {
    platform_download_for_os(download, cfg!(target_os = "ios"))
}

fn platform_download_for_os(download: Option<String>, is_ios: bool) -> Option<String> {
    if is_ios { None } else { download }
}

fn trusted_apk_url_for_channel(raw: &str, channel: UpdateChannel) -> Option<String> {
    let url = raw.trim();
    let rest = url.strip_prefix(channel.download_prefix())?;
    if rest.is_empty()
        || rest.contains("..")
        || rest.contains('?')
        || rest.contains('#')
        || rest.chars().any(char::is_whitespace)
    {
        return None;
    }
    let (tag, asset) = rest.split_once('/')?;
    if tag.is_empty() || asset.is_empty() || asset.contains('/') || !asset.ends_with(".apk") {
        return None;
    }
    Some(url.to_owned())
}

#[cfg(test)]
fn trusted_apk_url(raw: &str) -> Option<String> {
    trusted_apk_url_for_channel(raw, UpdateChannel::Stable)
}

fn availability_from_release(release: Release) -> Availability {
    if is_newer(&release.version, env!("CARGO_PKG_VERSION")) {
        // A newer release is a new thing to hand over, whatever was handed
        // over before.
        HANDED_OFF.with(|slot| *slot.borrow_mut() = None);
        Availability::Available {
            version: release.version,
            download: platform_download(release.download),
        }
    } else {
        Availability::Current
    }
}

async fn ask_release_feed(channel: UpdateChannel) -> Availability {
    // Prefer the published `vibex-update.json` manifest served directly from
    // `github.com` so normal update checks do not hit GitHub's unauthenticated
    // `api.github.com` 60 req/hr rate limit. Fall back to the Releases REST API
    // if a release omits the manifest or the host fails to follow redirects.
    let manifest_request = HttpRequest::get(channel.manifest_url())
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT);
    if let Ok(response) = fetch(manifest_request).await
        && response.ok()
        && let Some(release) = release_from_manifest_for_channel(&response.text(), channel)
    {
        return availability_from_release(release);
    }

    let request = HttpRequest::get(channel.releases_api_url())
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", USER_AGENT);
    match fetch(request).await {
        Ok(response) if response.ok() => {
            match release_from_for_channel(&response.text(), channel) {
                Some(release) => availability_from_release(release),
                None => Availability::Failed(Some(
                    copy::text("No release information", "没有发布信息", "沒有發佈資訊").to_owned(),
                )),
            }
        }
        Ok(response) => Availability::Failed(Some(format!("HTTP {}", response.status()))),
        Err(error) => Availability::Failed(Some(error)),
    }
}

fn refresh_if_stale() {
    if now_ms() >= NEXT_CHECK_MS.with(Cell::get) {
        refresh_inner(false);
    }
}

fn open_releases() {
    let url = releases_page();
    Owner::detached().run(|| {
        drop(spawn(async move {
            let _ = nsh_core::element::open_url(url).await;
        }));
    });
}

/// A release: the version its tag names, and the package it publishes.
struct Release {
    /// The version without its leading `v`.
    version: String,
    /// The Android package, when the release has one.
    download: Option<String>,
}

#[derive(serde::Deserialize)]
struct ManifestBody {
    #[serde(default)]
    channel: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    artifacts: Vec<ManifestArtifact>,
}

#[derive(serde::Deserialize)]
struct ManifestArtifact {
    #[serde(default)]
    os: String,
    #[serde(default)]
    package: String,
    #[serde(default)]
    url: String,
}

#[derive(serde::Deserialize)]
struct ReleaseBody {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    assets: Vec<AssetBody>,
}

#[derive(serde::Deserialize)]
struct AssetBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
}

fn release_from_manifest_for_channel(body: &str, channel: UpdateChannel) -> Option<Release> {
    let manifest: ManifestBody = serde_json::from_str(body).ok()?;
    let declared_channel = manifest.channel.trim();
    if !declared_channel.is_empty() && !declared_channel.eq_ignore_ascii_case(channel.to_storage())
    {
        return None;
    }
    let raw_version = if !manifest.version.trim().is_empty() {
        manifest.version.trim()
    } else {
        manifest.tag.trim()
    };
    let version = raw_version.trim_start_matches('v').to_owned();
    if version.is_empty() {
        return None;
    }
    let download = manifest
        .artifacts
        .iter()
        .filter(|artifact| {
            artifact.os.eq_ignore_ascii_case("android")
                && (artifact.package.eq_ignore_ascii_case("apk")
                    || artifact.url.trim().ends_with(".apk"))
        })
        .find_map(|artifact| trusted_apk_url_for_channel(&artifact.url, channel));
    Some(Release { version, download })
}

#[cfg(test)]
fn release_from_manifest(body: &str) -> Option<Release> {
    release_from_manifest_for_channel(body, UpdateChannel::Stable)
}

fn release_from_for_channel(body: &str, channel: UpdateChannel) -> Option<Release> {
    let release: ReleaseBody = serde_json::from_str(body).ok()?;
    let version = release.tag_name.trim().trim_start_matches('v').to_owned();
    if version.is_empty() {
        return None;
    }
    let download = release
        .assets
        .iter()
        .filter(|asset| asset.name.ends_with(".apk"))
        .find_map(|asset| trusted_apk_url_for_channel(&asset.browser_download_url, channel));
    Some(Release { version, download })
}

#[cfg(test)]
fn release_from(body: &str) -> Option<Release> {
    release_from_for_channel(body, UpdateChannel::Stable)
}

fn is_newer(remote: &str, local: &str) -> bool {
    match (
        semver::Version::parse(remote),
        semver::Version::parse(local),
    ) {
        (Ok(remote), Ok(local)) => remote > local,
        // A tag the semantic parser rejects still compares the way the old
        // check did: equal, or not.
        _ => remote != local,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

thread_local! {
    /// The last release handed to the host and when its cooldown expires.
    static HANDED_OFF: RefCell<Option<(String, u64)>> = const { RefCell::new(None) };
    /// The release waiting for the host's downloader.
    static PENDING_INSTALL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// When the feed may be asked again.
    static NEXT_CHECK_MS: Cell<u64> = const { Cell::new(0) };
    /// A request is already on its way.
    static CHECKING: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "schema": 1,
        "version": "0.2.0",
        "tag": "v0.2.0",
        "artifacts": [
            {"os": "macos", "arch": "arm64", "package": "app",
             "url": "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-macos-aarch64-app.dmg"},
            {"os": "android", "arch": "arm64", "package": "apk",
             "url": "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-android-arm64.apk"}
        ]
    }"#;

    const RELEASE: &str = r#"{
        "tag_name": "v0.2.0",
        "assets": [
            {"name": "vibex-0.2.0-android-arm64.apk",
             "browser_download_url": "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-android-arm64.apk"},
            {"name": "vibex-0.2.0-source.tar.gz",
             "browser_download_url": "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-source.tar.gz"}
        ]
    }"#;

    #[test]
    fn endpoints_point_to_vibex_ai_repo() {
        assert_eq!(
            RELEASES_MANIFEST,
            "https://github.com/vibex-ai/vibex/releases/latest/download/vibex-update.json"
        );
        assert_eq!(
            RELEASES_API,
            "https://api.github.com/repos/vibex-ai/vibex/releases/latest"
        );
        assert_eq!(RELEASES_PAGE, "https://github.com/vibex-ai/vibex/releases");
    }

    #[test]
    fn a_manifest_names_its_version_and_android_apk() {
        let release = release_from_manifest(MANIFEST).expect("the manifest parses");
        assert_eq!(release.version, "0.2.0");
        assert_eq!(
            release.download.as_deref(),
            Some(
                "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-android-arm64.apk"
            )
        );
    }

    #[test]
    fn a_manifest_without_android_apk_has_no_download() {
        let release = release_from_manifest(r#"{"tag": "v0.2.0", "artifacts": []}"#)
            .expect("the manifest parses");
        assert_eq!(release.version, "0.2.0");
        assert!(release.download.is_none());
    }

    #[test]
    fn a_release_names_its_version_and_its_package() {
        let release = release_from(RELEASE).expect("the feed parses");
        assert_eq!(release.version, "0.2.0");
        assert_eq!(
            release.download.as_deref(),
            Some(
                "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-android-arm64.apk"
            )
        );
    }

    #[test]
    fn a_release_without_a_package_has_no_download() {
        let release =
            release_from(r#"{"tag_name": "v0.2.0", "assets": []}"#).expect("the feed parses");
        assert!(release.download.is_none());
    }

    #[test]
    fn untrusted_download_urls_are_rejected() {
        for bad in [
            "https://example.com/vibex-0.2.0.apk",
            "http://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0.apk",
            "https://github.com/other/vibex/releases/download/v0.2.0/vibex-0.2.0.apk",
            "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/../evil.apk",
            "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0.apk?redirect=1",
            "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0.dmg",
        ] {
            assert!(
                trusted_apk_url(bad).is_none(),
                "untrusted URL should be rejected: {bad}"
            );
        }

        let manifest = r#"{
            "version": "0.2.0",
            "artifacts": [
                {"os": "android", "package": "apk", "url": "https://example.com/evil.apk"}
            ]
        }"#;
        let release = release_from_manifest(manifest).expect("version still parses");
        assert_eq!(release.version, "0.2.0");
        assert!(release.download.is_none());
    }

    #[test]
    fn ios_clears_android_apk_download_so_install_opens_releases_page() {
        let apk = Some(
            "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-android-arm64.apk"
                .to_owned(),
        );
        assert!(platform_download_for_os(apk.clone(), true).is_none());
        assert_eq!(platform_download_for_os(apk.clone(), false), apk);
    }

    #[test]
    fn a_body_that_is_not_a_release_is_no_answer() {
        assert!(release_from("{}").is_none());
        assert!(release_from("not json").is_none());
        assert!(release_from_manifest("{}").is_none());
        assert!(release_from_manifest("not json").is_none());
    }

    #[test]
    fn only_a_newer_version_is_an_update() {
        assert!(is_newer("0.2.0", "0.1.10"));
        assert!(!is_newer("0.1.10", "0.1.10"));
        assert!(!is_newer("0.1.9", "0.1.10"));
        // A tag the semantic parser rejects still compares: equal, or not.
        assert!(is_newer("0.2.0-rc.1+build", "0.1.10"));
    }

    #[test]
    fn the_about_line_names_the_release() {
        let available = Availability::Available {
            version: "0.2.0".to_owned(),
            download: None,
        };
        assert!(format!("{:?}", available).contains("0.2.0"));
    }

    #[test]
    fn nightly_channel_uses_dedicated_repo_and_enforces_boundary() {
        assert_eq!(
            UpdateChannel::Nightly.manifest_url(),
            "https://github.com/vibex-ai/vibex-nightly/releases/latest/download/vibex-update.json"
        );
        assert_eq!(
            UpdateChannel::Nightly.releases_page_url(),
            "https://github.com/vibex-ai/vibex-nightly/releases"
        );
        assert_eq!(
            UpdateChannel::default_for_version("0.1.15-nightly.1.20261213"),
            UpdateChannel::Nightly
        );
        assert_eq!(
            UpdateChannel::default_for_version("0.1.14"),
            UpdateChannel::Stable
        );

        let nightly_manifest = r#"{
            "schema": 1,
            "channel": "nightly",
            "version": "0.1.15-nightly.2.20261214",
            "tag": "v0.1.15-nightly.2.20261214",
            "artifacts": [
                {"os": "android", "arch": "arm64", "package": "apk",
                 "url": "https://github.com/vibex-ai/vibex-nightly/releases/download/v0.1.15-nightly.2.20261214/vibex-0.1.15-nightly.2.20261214-android-arm64.apk"}
            ]
        }"#;
        let release = release_from_manifest_for_channel(nightly_manifest, UpdateChannel::Nightly)
            .expect("nightly manifest parses");
        assert_eq!(release.version, "0.1.15-nightly.2.20261214");
        assert!(release.download.is_some());

        // Cross-channel rejection: Stable must reject a Nightly manifest.
        assert!(
            release_from_manifest_for_channel(nightly_manifest, UpdateChannel::Stable).is_none()
        );
        // Cross-repo APK URL rejection: Nightly must reject a Stable repo APK URL.
        assert!(
            trusted_apk_url_for_channel(
                "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-android-arm64.apk",
                UpdateChannel::Nightly
            )
            .is_none()
        );
        // Nightly version ordering against Stable.
        assert!(is_newer("0.1.15-nightly.1.20261213", "0.1.14"));
        assert!(is_newer(
            "0.1.15-nightly.2.20261214",
            "0.1.15-nightly.1.20261213"
        ));
        assert!(is_newer("0.1.15", "0.1.15-nightly.99.20270322"));
    }
}

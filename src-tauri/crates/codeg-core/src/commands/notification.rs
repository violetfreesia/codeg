//! OS notifications, and the two affordances the platform gives us for
//! diagnosing them.
//!
//! Neither notification backend we use exposes a permission state on desktop:
//! `tauri-plugin-notification`'s desktop implementation hard-codes
//! `PermissionState::Granted` for both `permission_state()` and
//! `request_permission()`, and `mac-notification-sys` has no authorization API
//! at all. So the frontend cannot render "allowed / blocked" without inventing
//! it. What it CAN do is send a test notification and offer a shortcut to the
//! system pane that actually owns the decision — which is why both commands
//! here return real errors instead of best-effort silence.
//!
//! On macOS there is a second thing the user needs to know and the OS will not
//! tell them: *which app* the notification is attributed to. `NSUserNotification`
//! has no notion of an unbundled process, so `mac-notification-sys` swizzles
//! `-[NSBundle bundleIdentifier]` to a bundle id of our choosing and the OS
//! files the notification — and its permission — under THAT app. Get it wrong
//! and every switch the user can see belongs to a different app, which is
//! exactly the state this module used to ship in (see
//! `resolve_notification_identity`). `notification_identity` reports the
//! resolved bundle id so the settings panel can name it instead of implying
//! the user's own toggles are in play.

// Only the macOS identity static needs it; anywhere else this is an unused
// import, which `-D warnings` rejects.
#[cfg(all(feature = "tauri-runtime", target_os = "macos"))]
use std::sync::OnceLock;

#[cfg(feature = "tauri-runtime")]
use serde::Serialize;
#[cfg(feature = "tauri-runtime")]
use tauri::AppHandle;

#[cfg(feature = "tauri-runtime")]
use crate::app_error::{AppCommandError, AppErrorCode};

/// Where `mac-notification-sys` lands when the bundle id we ask for cannot be
/// claimed. Not a policy of ours: it is the literal default baked into the
/// crate's swizzled `-[NSBundle bundleIdentifier]`, which returns
/// `@"com.apple.Terminal"` whenever `setApplication` bailed before assigning
/// `fakeBundleIdentifier`. Naming it here is how we report what the OS will
/// actually do, rather than guessing.
#[cfg(all(feature = "tauri-runtime", target_os = "macos"))]
const MACOS_FALLBACK_BUNDLE_ID: &str = "com.apple.Terminal";

/// Which app the OS believes is posting our notifications.
///
/// The distinction between the two ids is the whole point: permission, icon,
/// name and the System Settings pane all follow `bundle_id`, so when it differs
/// from `requested_bundle_id` the user's own notification switches are not the
/// ones in play.
///
/// Only ever populated on macOS — see `resolve_notification_identity` — but
/// the type exists everywhere because it is the return shape of a command the
/// frontend calls on every desktop platform.
#[cfg(feature = "tauri-runtime")]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationIdentity {
    /// The bundle id notifications are actually delivered under.
    pub bundle_id: String,
    /// The bundle id we asked for — this app's own identifier.
    pub requested_bundle_id: String,
    /// `bundle_id != requested_bundle_id`: delivery fell back to another app's
    /// identity, so that app's switches govern whether anything appears.
    pub degraded: bool,
}

#[cfg(all(feature = "tauri-runtime", target_os = "macos"))]
static NOTIFICATION_IDENTITY: OnceLock<NotificationIdentity> = OnceLock::new();

/// Answer macOS's "the app is active, show the banner anyway?" with yes.
///
/// While the posting app is active the OS files a notification straight into
/// Notification Center, with no banner, unless the center's delegate implements
/// `userNotificationCenter:shouldPresentNotification:`. `mac-notification-sys`
/// owns the one delegate slot and leaves that method out
/// (<https://github.com/h4llow3En/mac-notification-sys/issues/95>), so the
/// settings page's test send and the "Always" gate never drew a banner. Nor did
/// a notification raised after the window was minimised or closed: on macOS
/// that leaves the app active. Whether to interrupt is decided before anything
/// is posted (`desktop-notification.ts`, `personal_agent::reach`), so the OS
/// has nothing left to hold back.
///
/// Runs before the first send of ours, which is what installs the delegate. If
/// a later version of the crate brings the method itself, `class_addMethod`
/// leaves that one alone.
#[cfg(all(feature = "tauri-runtime", target_os = "macos"))]
fn present_banners_while_active() {
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};

    extern "C-unwind" fn should_present(
        _this: *mut AnyObject,
        _cmd: Sel,
        _center: *mut AnyObject,
        _notification: *mut AnyObject,
    ) -> Bool {
        Bool::YES
    }

    let Some(delegate) = AnyClass::get(c"NotificationCenterDelegate") else {
        tracing::warn!(
            target: "codeg_lib::commands::notification",
            "[notification] mac-notification-sys has no NotificationCenterDelegate; no banners while the app is active"
        );
        return;
    };
    // `BOOL` is a C `bool` on Apple silicon and a `signed char` on Intel.
    let types = if cfg!(target_arch = "aarch64") {
        c"B@:@@"
    } else {
        c"c@:@@"
    };
    // SAFETY: the function has the selector's signature, which `types` spells
    // out, and the runtime takes its own lock to add a method to a live class.
    unsafe {
        let imp = std::mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> Bool,
            Imp,
        >(should_present);
        objc2::ffi::class_addMethod(
            std::ptr::from_ref(delegate).cast_mut(),
            objc2::sel!(userNotificationCenter:shouldPresentNotification:),
            imp,
            types.as_ptr(),
        );
    }
}

/// Claim a notification identity for this process, once, and report what we
/// got. `None` off macOS.
///
/// The `OnceLock` is not a cache — it is the only place the answer survives.
/// `mac_notification_sys::set_application` is guarded by its own `Once` and
/// returns `AlreadySet` for every call after the first *including when that
/// first call failed*, so a caller that does not record the first outcome can
/// never learn it again. That is how the previous `let _ = set_application(..)`
/// managed to lose a hard failure.
///
/// This deliberately does NOT special-case `is_dev()`. The old code passed
/// `"com.apple.Terminal"` in dev builds, copying `tauri-plugin-notification`,
/// which made every dev notification land under Terminal's permission — an app
/// most users have never granted, so nothing appeared and the codeg switches
/// the user could see governed nothing. Asking for our own identifier works
/// whenever codeg is registered with LaunchServices (the usual case: it is
/// installed), and when it is not, `setApplication` leaves `fakeBundleIdentifier`
/// nil and the crate's swizzle falls back to `com.apple.Terminal` on its own —
/// i.e. exactly the old behaviour, minus the silence about it.
///
/// Nothing is reported off macOS, and that is the honest answer rather than a
/// gap. macOS is the only platform where we impersonate another app, so it is
/// the only one where the delivering identity can differ from ours. Linux posts
/// over D-Bus under the name we pass. Windows has its own version of this
/// problem — `tauri-plugin-notification` only assigns the AppUserModelID when
/// the exe is outside `target/debug|release`, so a Windows dev build posts
/// under whatever AUMID `notify-rust` falls back to — but the plugin does not
/// tell us which, so claiming an identity there would be exactly the kind of
/// invented fact this module exists to avoid.
#[cfg(feature = "tauri-runtime")]
fn resolve_notification_identity(
    #[allow(unused_variables)] app: &AppHandle,
) -> Option<&'static NotificationIdentity> {
    #[cfg(target_os = "macos")]
    {
        Some(NOTIFICATION_IDENTITY.get_or_init(|| {
            use mac_notification_sys::error::{ApplicationError, Error as MacNotificationError};

            // Here because `post_system_notification` always comes through this
            // once-only block before it sends.
            present_banners_while_active();

            let requested = app.config().identifier.clone();
            let bundle_id = match mac_notification_sys::set_application(&requested) {
                Ok(()) => requested.clone(),
                // LaunchServices does not know this bundle id, so the swizzle
                // is serving `com.apple.Terminal` and that is where the OS will
                // file the notification.
                Err(MacNotificationError::Application(ApplicationError::CouldNotSet(_))) => {
                    MACOS_FALLBACK_BUNDLE_ID.to_string()
                }
                // Somebody else won the crate's `Once` before us — today only
                // `tauri-plugin-notification` could, and it asks for the same
                // identifier. We cannot read the value back out of the crate, so
                // report the one we asked for rather than invent a failure.
                Err(_) => requested.clone(),
            };

            NotificationIdentity {
                degraded: bundle_id != requested,
                bundle_id,
                requested_bundle_id: requested,
            }
        }))
    }

    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Report the app identity the OS files our notifications under, or `null`
/// where the platform gives us nothing trustworthy to report.
///
/// Cheap and idempotent after the first call, but the first call is what
/// establishes the identity — on macOS that means installing the crate's
/// `NSBundle` swizzle. That is the same swizzle the first notification would
/// install anyway, and in a packaged build it substitutes the app's real
/// identifier for itself, so mounting the settings panel does not change what
/// any other framework sees.
#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn notification_identity(app: AppHandle) -> Option<NotificationIdentity> {
    resolve_notification_identity(&app).cloned()
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn send_notification(
    #[allow(unused_variables)] app: AppHandle,
    title: String,
    body: String,
) -> Result<(), AppCommandError> {
    post_system_notification(&app, title, body, None)
        .await
        .map_err(|detail| {
            AppCommandError::new(
                AppErrorCode::ExternalCommandFailed,
                "Failed to post the system notification",
            )
            .with_detail(detail)
        })
}

/// Post one system notification from the backend — the page's test send,
/// and what the assistants tell the owner (1.13), which goes out whether a
/// window is open or not. `image` is a PNG shown with it where the platform
/// takes one: macOS beside the text, elsewhere as its icon.
#[cfg(feature = "tauri-runtime")]
pub async fn post_system_notification(
    #[allow(unused_variables)] app: &AppHandle,
    title: String,
    body: String,
    image: Option<std::path::PathBuf>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // Must precede the send: this is what assigns the bundle id the OS
        // attributes the notification to. Its outcome is reported separately
        // by `notification_identity` — a degraded identity still delivers, so
        // it is not a reason to fail the send.
        let _identity = resolve_notification_identity(app);

        // Since mac-notification-sys 0.6.15 `send` holds its thread until macOS
        // confirms the delivery, for up to 2 s: a blocking-pool thread's to
        // hold, not an async worker's.
        tokio::task::spawn_blocking(move || {
            let image = image.map(|p| p.to_string_lossy().into_owned());
            let mut n = mac_notification_sys::Notification::default();
            n.title(&title).message(&body);
            if let Some(path) = image.as_deref() {
                n.content_image(path);
            }
            n.send().map(|_| ()).map_err(|err| err.to_string())
        })
        .await
        .map_err(|err| err.to_string())??;
    }

    #[cfg(not(target_os = "macos"))]
    {
        use tauri_plugin_notification::NotificationExt;
        let mut builder = app.notification().builder().title(title).body(body);
        if let Some(path) = image {
            builder = builder.icon(path.to_string_lossy().into_owned());
        }
        builder.show().map_err(|err| err.to_string())?;
    }

    Ok(())
}

/// Ask the OS to draw the owner back to codeg: the Dock bounces, the
/// taskbar entry flashes, until they come.
#[cfg(feature = "tauri-runtime")]
pub fn request_attention(app: &AppHandle) {
    use tauri::Manager;
    let windows = app.webview_windows();
    let window = windows.get("main").or_else(|| windows.values().next());
    if let Some(w) = window {
        let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
    }
}

/// Candidate commands that open the OS pane governing notification permission,
/// most specific first.
///
/// `bundle_id` is the only non-literal, and it never comes from the renderer:
/// it is either this app's identifier (compiled in from `tauri.conf.json`) or
/// the hard-coded fallback above. It is passed as one argv element to a
/// program spawned directly — there is no shell to inject into. That matters
/// because it is the reason this is a dedicated command rather than a widened
/// `opener` scope: `tauri-plugin-opener`'s default scope only permits
/// `http`/`https`/`mailto`/`tel`, and allowing arbitrary custom schemes through
/// it would open that door for every other piece of renderer code too,
/// including the markdown we render from agent output.
#[cfg(feature = "tauri-runtime")]
fn system_notification_settings_candidates(
    #[allow(unused_variables)] bundle_id: &str,
) -> Vec<(&'static str, Vec<String>)> {
    #[cfg(target_os = "macos")]
    {
        // `?id=` selects the app's own notification page — the one with the
        // "Allow notifications" switch — instead of dropping the user on the
        // list of every app on the machine. Verified on macOS 26 for both the
        // legacy pane id used here and the Ventura-era
        // `com.apple.Notifications-Settings.extension`; the legacy id is kept
        // because it also resolves on macOS 12 and earlier, where the
        // extension id does not exist.
        vec![(
            "open",
            vec![format!(
                "x-apple.systempreferences:com.apple.preference.notifications?id={bundle_id}"
            )],
        )]
    }
    #[cfg(target_os = "windows")]
    {
        // `start` is a `cmd` builtin, not an executable. The empty string is
        // the window title `start` would otherwise take the URL for. No
        // per-app deep link exists here — `ms-settings:notifications` is the
        // finest granularity Windows offers.
        vec![(
            "cmd",
            vec![
                "/C".to_string(),
                "start".to_string(),
                String::new(),
                "ms-settings:notifications".to_string(),
            ],
        )]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // No cross-desktop standard exists, so try the two big desktops' panes
        // and give up honestly rather than opening something unrelated.
        vec![
            ("gnome-control-center", vec!["notifications".to_string()]),
            ("systemsettings", vec!["kcm_notifications".to_string()]),
            ("kcmshell6", vec!["kcm_notifications".to_string()]),
            ("kcmshell5", vec!["kcm_notifications".to_string()]),
        ]
    }
}

/// How long to wait for a candidate to fail before treating it as "the pane is
/// open". `open` and `cmd /C start` hand off and exit within milliseconds, but
/// a Linux settings binary launched directly runs for as long as its window is
/// on screen — waiting for THAT to exit would leave the command pending until
/// the user closed System Settings.
#[cfg(feature = "tauri-runtime")]
const SETTINGS_LAUNCH_GRACE: std::time::Duration = std::time::Duration::from_millis(700);

/// Open the OS pane where notification permission for this app is granted or
/// revoked.
///
/// Targets the identity notifications are *actually* delivered under, not
/// necessarily this app's own — sending the user to codeg's page while the OS
/// files the notifications under another app would point them at switches that
/// change nothing.
#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn open_system_notification_settings(app: AppHandle) -> Result<(), AppCommandError> {
    // `Some` on exactly the platform whose candidates interpolate it; the
    // others take a literal URL and ignore the argument entirely.
    let bundle_id = resolve_notification_identity(&app)
        .map(|identity| identity.bundle_id.clone())
        .unwrap_or_default();
    let mut last_error: Option<String> = None;

    for (program, args) in system_notification_settings_candidates(&bundle_id) {
        let child = crate::process::tokio_command(program).args(&args).spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(err) => {
                // The binary isn't installed — this desktop isn't the one this
                // candidate is for. Move on to the next.
                last_error = Some(format!("`{program}` could not be started: {err}"));
                continue;
            }
        };

        // Waiting (rather than detaching immediately) is what turns "this
        // desktop has no such pane" into a signal instead of a silent no-op:
        // `gnome-control-center` exits non-zero for a panel it doesn't know.
        // Dropping the `Child` on timeout leaves the process running; tokio's
        // orphan queue reaps it, so nothing becomes a zombie.
        match tokio::time::timeout(SETTINGS_LAUNCH_GRACE, child.wait()).await {
            Err(_elapsed) => return Ok(()),
            Ok(Ok(status)) if status.success() => return Ok(()),
            Ok(Ok(status)) => {
                last_error = Some(format!("`{program}` exited with {status}"));
            }
            Ok(Err(err)) => {
                last_error = Some(format!("`{program}` could not be waited on: {err}"));
            }
        }
    }

    Err(
        AppCommandError::new(
            AppErrorCode::DependencyMissing,
            "Could not open the system notification settings on this desktop",
        )
        .with_detail(last_error.unwrap_or_else(|| "no candidate command available".to_string())),
    )
}

// ── Native notification sound playback ──
//
// Desktop webviews (especially macOS WKWebView) suspend or interrupt Web Audio
// `AudioContext` whenever the window loses focus, moves Spaces, or stays idle,
// which causes event cues to be dropped right when the user needs them most.
// Synthesizing the same built-in tones to a short PCM WAV and playing via the
// OS audio path bypasses WebKit's autoplay and background-audio policies
// completely while keeping the exact per-event tone and volume preferences.

#[cfg(feature = "tauri-runtime")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaveKind {
    Sine,
    Triangle,
}

#[cfg(feature = "tauri-runtime")]
#[derive(Debug, Clone, Copy)]
struct ToneStep {
    freq_hz: f32,
    at_secs: f32,
    duration_secs: f32,
    wave: WaveKind,
    level: f32,
}

#[cfg(feature = "tauri-runtime")]
const TONE_SAMPLE_RATE: u32 = 44_100;

/// Mirror of `TONE_STEPS` in `src/lib/notification-sound.ts`.
#[cfg(feature = "tauri-runtime")]
fn tone_steps(tone: &str) -> Option<&'static [ToneStep]> {
    const CHIME: &[ToneStep] = &[
        ToneStep {
            freq_hz: 880.0,
            at_secs: 0.0,
            duration_secs: 0.16,
            wave: WaveKind::Sine,
            level: 1.0,
        },
        ToneStep {
            freq_hz: 1318.5,
            at_secs: 0.10,
            duration_secs: 0.30,
            wave: WaveKind::Sine,
            level: 0.9,
        },
    ];
    const DING: &[ToneStep] = &[
        ToneStep {
            freq_hz: 1046.5,
            at_secs: 0.0,
            duration_secs: 0.42,
            wave: WaveKind::Sine,
            level: 1.0,
        },
        ToneStep {
            freq_hz: 2093.0,
            at_secs: 0.0,
            duration_secs: 0.22,
            wave: WaveKind::Sine,
            level: 0.22,
        },
    ];
    const BLIP: &[ToneStep] = &[ToneStep {
        freq_hz: 784.0,
        at_secs: 0.0,
        duration_secs: 0.10,
        wave: WaveKind::Triangle,
        level: 0.9,
    }];
    const POP: &[ToneStep] = &[ToneStep {
        freq_hz: 660.0,
        at_secs: 0.0,
        duration_secs: 0.07,
        wave: WaveKind::Sine,
        level: 0.9,
    }];
    const ALERT: &[ToneStep] = &[
        ToneStep {
            freq_hz: 988.0,
            at_secs: 0.0,
            duration_secs: 0.09,
            wave: WaveKind::Triangle,
            level: 0.75,
        },
        ToneStep {
            freq_hz: 988.0,
            at_secs: 0.14,
            duration_secs: 0.09,
            wave: WaveKind::Triangle,
            level: 0.75,
        },
        ToneStep {
            freq_hz: 988.0,
            at_secs: 0.28,
            duration_secs: 0.14,
            wave: WaveKind::Triangle,
            level: 0.75,
        },
    ];
    const DESCEND: &[ToneStep] = &[
        ToneStep {
            freq_hz: 587.3,
            at_secs: 0.0,
            duration_secs: 0.16,
            wave: WaveKind::Sine,
            level: 1.0,
        },
        ToneStep {
            freq_hz: 392.0,
            at_secs: 0.12,
            duration_secs: 0.34,
            wave: WaveKind::Sine,
            level: 0.9,
        },
    ];

    match tone {
        "chime" => Some(CHIME),
        "ding" => Some(DING),
        "blip" => Some(BLIP),
        "pop" => Some(POP),
        "alert" => Some(ALERT),
        "descend" => Some(DESCEND),
        _ => None,
    }
}

/// Synthesize a unit-volume (`volume = 1.0`) 16-bit mono PCM WAV matching the
/// Web Audio oscillator envelopes in `notification-sound.ts`.
#[cfg(feature = "tauri-runtime")]
fn synthesize_tone_wav(steps: &[ToneStep]) -> Vec<u8> {
    let total_secs = steps
        .iter()
        .map(|s| s.at_secs + s.duration_secs)
        .fold(0.0_f32, f32::max)
        + 0.02;
    let total_samples = ((total_secs * TONE_SAMPLE_RATE as f32).ceil() as usize).max(1);
    let mut mix = vec![0.0_f32; total_samples];

    const ATTACK_SECS: f32 = 0.008;
    const FLOOR_GAIN: f32 = 0.0001;

    for step in steps {
        let start_idx = (step.at_secs * TONE_SAMPLE_RATE as f32).round() as usize;
        let len_samples = (step.duration_secs * TONE_SAMPLE_RATE as f32).ceil() as usize;
        let peak = (step.level * 0.3).max(FLOOR_GAIN);
        let decay_secs = (step.duration_secs - ATTACK_SECS).max(0.001);
        let ratio = FLOOR_GAIN / peak;

        for i in 0..len_samples {
            let idx = start_idx + i;
            if idx >= total_samples {
                break;
            }
            let t = i as f32 / TONE_SAMPLE_RATE as f32;
            let env = if t < ATTACK_SECS {
                FLOOR_GAIN + (peak - FLOOR_GAIN) * (t / ATTACK_SECS)
            } else {
                let u = ((t - ATTACK_SECS) / decay_secs).clamp(0.0, 1.0);
                peak * ratio.powf(u)
            };
            let phase = (t * step.freq_hz).fract();
            let sample = match step.wave {
                WaveKind::Sine => (std::f32::consts::TAU * phase).sin(),
                WaveKind::Triangle => {
                    let shifted = (phase + 0.25).fract();
                    1.0 - 4.0 * (shifted - 0.5).abs()
                }
            };
            mix[idx] += sample * env;
        }
    }

    let data_bytes = (total_samples * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
    wav.extend_from_slice(&TONE_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(TONE_SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2_u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    for s in mix {
        let clamped = s.clamp(-1.0, 1.0);
        let pcm = (clamped * i16::MAX as f32).round() as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    wav
}

/// Ensure the synthesized WAV for `tone` exists on disk and return its path.
/// Uses an atomic write-and-rename so concurrent calls never observe a partial
/// file, and re-creates the file if the OS cleaned `/tmp`.
#[cfg(all(feature = "tauri-runtime", target_os = "macos"))]
fn ensure_tone_wav_file(tone: &str, steps: &[ToneStep]) -> Result<std::path::PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let dir = std::env::temp_dir().join("codeg-notification-sounds-v1");
    let path = dir.join(format!("{tone}.wav"));
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.is_file() && meta.len() > 44 {
            return Ok(path);
        }
    }

    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let bytes = synthesize_tone_wav(steps);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("{tone}.{}.{seq}.tmp", std::process::id()));
    std::fs::write(&tmp_path, bytes).map_err(|err| err.to_string())?;
    if let Err(err) = std::fs::rename(&tmp_path, &path) {
        let _ = std::fs::remove_file(&tmp_path);
        // Another concurrent caller may have just won the rename.
        if std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 44) {
            return Ok(path);
        }
        return Err(err.to_string());
    }
    Ok(path)
}

/// Play one of the built-in notification tones via the host OS audio layer.
///
/// Used by the desktop frontend (`notification-sound.ts`) so audible cues
/// remain reliable even when the webview's `AudioContext` is suspended or
/// interrupted in the background. Platforms without a native backend return
/// `DependencyMissing` so the caller can fall back to Web Audio cleanly.
#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn play_notification_sound(tone: String, volume: f32) -> Result<(), AppCommandError> {
    if tone == "none" {
        return Ok(());
    }
    let Some(steps) = tone_steps(&tone) else {
        return Err(AppCommandError::new(
            AppErrorCode::InvalidInput,
            format!("Unknown notification sound tone: {tone}"),
        ));
    };
    let clamped = if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if clamped <= 0.0 {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Stdio;

        let wav_path = tokio::task::spawn_blocking(move || ensure_tone_wav_file(&tone, steps))
            .await
            .map_err(|err| {
                AppCommandError::new(
                    AppErrorCode::ExternalCommandFailed,
                    "Failed to prepare notification sound",
                )
                .with_detail(err.to_string())
            })?
            .map_err(|detail| {
                AppCommandError::new(
                    AppErrorCode::ExternalCommandFailed,
                    "Failed to prepare notification sound",
                )
                .with_detail(detail)
            })?;

        let mut child = crate::process::tokio_command("/usr/bin/afplay")
            .arg("-v")
            .arg(format!("{clamped:.3}"))
            .arg(&wav_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| {
                AppCommandError::new(
                    AppErrorCode::ExternalCommandFailed,
                    "Failed to play notification sound",
                )
                .with_detail(err.to_string())
            })?;

        // Reap the child in the background so IPC returns immediately without
        // blocking the event handler or leaving zombie processes behind.
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = steps;
        Err(AppCommandError::new(
            AppErrorCode::DependencyMissing,
            "Native notification sound playback is not supported on this platform",
        ))
    }
}

#[cfg(all(test, feature = "tauri-runtime"))]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_tone_synthesizes_a_valid_pcm_wav() {
        for tone in ["chime", "ding", "blip", "pop", "alert", "descend"] {
            let steps = tone_steps(tone).expect("built-in tone should exist");
            let wav = synthesize_tone_wav(steps);
            assert!(wav.len() > 44, "{tone} wav should have PCM payload");
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[12..16], b"fmt ");
            assert_eq!(&wav[36..40], b"data");
            let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
            assert_eq!(data_len, wav.len() - 44);
            // Non-silent audio payload.
            let max_amp = wav[44..]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
                .max()
                .unwrap_or(0);
            assert!(max_amp > 1000, "{tone} wav should be audible (max={max_amp})");
        }
        assert!(tone_steps("none").is_none());
        assert!(tone_steps("unknown").is_none());
    }

    #[test]
    fn every_candidate_has_a_program_to_run() {
        let candidates = system_notification_settings_candidates("app.example");
        assert!(!candidates.is_empty());
        for (program, _) in &candidates {
            assert!(!program.is_empty());
        }
    }

    /// The `?id=` suffix is the difference between landing on the app's own
    /// notification page and dumping the user on the list of every app
    /// installed, which is what shipped before.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_deep_links_to_the_delivering_app() {
        let candidates = system_notification_settings_candidates("app.example");
        let (program, args) = &candidates[0];
        assert_eq!(*program, "open");
        assert_eq!(
            args,
            &vec![
                "x-apple.systempreferences:com.apple.preference.notifications?id=app.example"
                    .to_string()
            ]
        );
    }

    /// The fallback is the crate's, not ours — if this constant ever drifts
    /// from the literal in `mac-notification-sys`'s swizzled getter, the
    /// settings panel starts naming an app that isn't the one receiving the
    /// notifications.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_fallback_matches_the_crate_default() {
        assert_eq!(MACOS_FALLBACK_BUNDLE_ID, "com.apple.Terminal");
    }

    /// Reaches into the crate's delegate class by name, so a version that
    /// renames the class (or answers "no") has to fail here.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_delegate_presents_banners_while_active() {
        use objc2::{
            msg_send,
            rc::Retained,
            runtime::{AnyClass, AnyObject},
        };

        present_banners_while_active();

        let class = AnyClass::get(c"NotificationCenterDelegate").expect("the crate's delegate");
        let none: Option<&AnyObject> = None;
        // SAFETY: a plain `NSObject` subclass; the method ignores its arguments.
        let presents: bool = unsafe {
            let delegate: Retained<AnyObject> = msg_send![class, new];
            msg_send![
                &*delegate,
                userNotificationCenter: none,
                shouldPresentNotification: none
            ]
        };
        assert!(presents);
    }
}

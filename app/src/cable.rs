use crate::engine::CABLE_PLAYBACK;

/// Whether the virtual cable is installed. What we write to its playback side comes out of
/// "CABLE Output", which is the microphone other apps pick.
pub fn installed() -> bool {
    cfg!(not(windows)) || crate::engine::all_outputs().iter().any(|name| name.contains(CABLE_PLAYBACK))
}

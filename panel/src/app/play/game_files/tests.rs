use super::emulator_blocker;

/// The pinned release is offered to download with nothing chosen, and as an update of an
/// earlier release downloaded here; never over a program the player keeps elsewhere, nor
/// for a game it cannot play, which says why in place of the download.
#[cfg(windows)]
#[test]
fn the_recompiled_game_is_offered_to_download_or_to_update_an_earlier_release() {
    use super::recomp::{RecompOffer, recomp_offer};
    use std::path::Path;
    let folder = Path::new("panel");
    let earlier = folder
        .join("recomp")
        .join("B3313Recompiled-0.0.9-windows-x64")
        .join("B3313LiveRecompiled.exe");
    let own = Path::new("built").join("Game.exe");
    let why = || Some("plays another version".to_owned());
    assert_eq!(
        recomp_offer(None, Some(folder), None),
        Some(RecompOffer::Download)
    );
    assert_eq!(
        recomp_offer(None, Some(folder), why()),
        Some(RecompOffer::Unplayable("plays another version".to_owned()))
    );
    assert_eq!(
        recomp_offer(Some(&earlier), Some(folder), None),
        Some(RecompOffer::Update)
    );
    assert_eq!(recomp_offer(Some(&earlier), Some(folder), why()), None);
    assert_eq!(recomp_offer(Some(&own), Some(folder), None), None);
}

/// A download the player stopped chooses nothing, done or not, and says which it was; one
/// done chooses its program unless the player chose another by hand meanwhile.
#[cfg(windows)]
#[test]
fn a_stopped_download_changes_nothing_and_a_finished_one_respects_a_choice_since() {
    use super::recomp::Downloaded;
    use std::path::PathBuf;
    let program = PathBuf::from("Game.exe");
    let stopped = || Err("The download was stopped.".to_owned());
    assert_eq!(Downloaded::of(stopped(), true, false), Downloaded::Stopped);
    // Asked to stop while it was unpacked, which runs to its end.
    assert_eq!(
        Downloaded::of(Ok(program.clone()), true, false),
        Downloaded::DoneBeforeStopping
    );
    assert_eq!(
        Downloaded::of(Ok(program.clone()), false, false),
        Downloaded::Chosen(program.clone())
    );
    assert_eq!(
        Downloaded::of(Ok(program.clone()), false, true),
        Downloaded::Beside(program)
    );
    assert!(matches!(
        Downloaded::of(stopped(), false, false),
        Downloaded::Failed(_)
    ));
}

#[test]
fn join_needs_a_retroarch_or_parallel_launcher_unless_the_recompiled_game_is_chosen() {
    // The emulator: the one RetroArch running, the one picked of several, or Parallel
    // Launcher's to start with none running.
    assert_eq!(emulator_blocker(false, &[7], Some(7), false), None);
    assert_eq!(emulator_blocker(false, &[7, 8], Some(8), false), None);
    assert_eq!(emulator_blocker(false, &[], None, true), None);
    assert!(emulator_blocker(false, &[], None, false).is_some());
    assert!(emulator_blocker(false, &[7, 8], None, true).is_some());
    // The recompiled game is started by the session, with or without RetroArch running
    // and Parallel Launcher installed.
    assert_eq!(emulator_blocker(true, &[], None, false), None);
    assert_eq!(emulator_blocker(true, &[7, 8], None, false), None);
}

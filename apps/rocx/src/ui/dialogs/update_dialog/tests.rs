use rocx_i18n::{Locale, catalog};

use super::{UpdateDialogPhase, UpdateDialogState};
use crate::updater::{
    AvailableUpdate, DownloadProgress, GITHUB_RELEASES_WEB_URL, UpdateCheckOutcome, UpdateError,
};

fn sample_update(version: &str) -> AvailableUpdate {
    AvailableUpdate {
        version: version.to_owned(),
        tag_name: format!("v{version}-windows"),
        title: format!("Rocx v{version}"),
        notes: "Bug fixes".to_owned(),
        html_url: format!("https://github.com/ExcerWise/Rocx/releases/tag/v{version}-windows"),
        published_at: None,
        installer_asset: None,
        checksums_asset: None,
    }
}

#[test]
fn startup_check_respects_dismissed_version_and_stale_generations() {
    let mut st = UpdateDialogState::default();
    let gen0 = st.check_generation;
    let upd = sample_update("0.2.5");

    assert!(
        st.evaluate_startup_check_result(
            gen0,
            Ok(UpdateCheckOutcome::Available(Box::new(upd.clone()))),
            Some("0.2.5"),
        )
        .is_none()
    );
    assert_eq!(
        st.evaluate_startup_check_result(
            gen0,
            Ok(UpdateCheckOutcome::Available(Box::new(upd.clone()))),
            Some("0.2.4"),
        ),
        Some(upd.clone())
    );
    assert!(
        st.evaluate_startup_check_result(gen0, Err(UpdateError::Http("offline".to_owned())), None,)
            .is_none()
    );

    let gen1 = st.begin_manual_check();
    assert_eq!(st.phase, UpdateDialogPhase::Checking);
    assert!(st.triggered_manually);
    assert!(
        st.evaluate_startup_check_result(
            gen0,
            Ok(UpdateCheckOutcome::Available(Box::new(upd))),
            None
        )
        .is_none(),
        "stale startup check must not notify after manual check began"
    );
    assert_eq!(gen1, gen0 + 1);
}

#[test]
fn manual_check_ignores_dismissed_version_and_handles_cancel() {
    let mut st = UpdateDialogState::default();
    let gen1 = st.begin_manual_check();
    let cat = catalog(Locale::En);
    let upd = sample_update("0.2.5");

    assert!(st.apply_manual_check_result(
        gen1,
        Ok(UpdateCheckOutcome::Available(Box::new(upd.clone()))),
        cat
    ));
    assert_eq!(st.phase, UpdateDialogPhase::Available(upd.clone()));

    let progress = DownloadProgress::new(100);
    st.active_download = Some(progress.clone());
    st.phase = UpdateDialogPhase::Downloading {
        update: upd.clone(),
        downloaded_bytes: 50,
        total_bytes: 100,
    };
    st.cancel_active_download();
    assert!(progress.is_cancelled());
    assert_eq!(st.phase, UpdateDialogPhase::Available(upd));

    let gen2 = st.begin_manual_check();
    assert!(!st.apply_manual_check_result(
        gen1,
        Ok(UpdateCheckOutcome::UpToDate {
            current_version: "0.2.4".to_owned()
        }),
        cat
    ));
    assert!(st.apply_manual_check_result(gen2, Err(UpdateError::Http("timeout".to_owned())), cat));
    assert!(matches!(
        st.phase,
        UpdateDialogPhase::Error { ref release_url, .. } if release_url == GITHUB_RELEASES_WEB_URL
    ));
}

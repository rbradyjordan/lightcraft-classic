//! LightCraft Classic's update check is off; the updater's record of it names Classic's own downloads repository,
//! never upstream LightCraft's, and nothing the ArtCraft Launcher or craft-update would install over the app.

use craft_update::{Arch, Os, PackageKind, Platform, pick_asset};

#[test]
fn classic_checks_its_own_releases() {
    assert!(crate::channel::updates_off_for(false, true), "Classic's update check stays off");
    let app = &crate::UPDATE_APP;
    assert_eq!((app.id, app.name, app.repo), ("lightcraft-classic", "LightCraft Classic", "rbradyjordan/lightcraft-classic-releases"));
    assert_ne!(app.repo, craft_update::suite::LIGHTCRAFT.repo);
    assert_ne!(app.id, craft_update::suite::LIGHTCRAFT.id, "the launcher's pins and records for upstream must not apply");
    // never the app's own bundle id, so the updater doesn't take the running bundle for one it may replace
    assert_ne!(app.bundle_id(), "com.CalendTree.LightCraftClassicDesktop");
    assert_ne!(app.bundle_id(), craft_update::suite::LIGHTCRAFT.bundle_id());
}

#[test]
fn a_classic_release_is_found_and_only_offered_as_its_download_page() {
    let app = &crate::UPDATE_APP;
    let base = "https://github.com/rbradyjordan/lightcraft-classic-releases/releases/download/v0.22.7";
    let json = format!(
        r#"{{"tag_name":"v0.22.7","name":"LightCraft Classic 0.22.7","html_url":"https://github.com/rbradyjordan/lightcraft-classic-releases/releases/tag/v0.22.7","body":"","prerelease":false,"draft":false,"published_at":"2026-12-15T00:34:11Z","assets":[{{"name":"LightCraft-Classic-0.22.7.dmg","size":1,"browser_download_url":"{base}/LightCraft-Classic-0.22.7.dmg"}},{{"name":"LightCraft-Classic.dmg","size":1,"browser_download_url":"{base}/LightCraft-Classic.dmg"}}]}}"#
    );
    let release = craft_update::parse_github_release(&json, app.repo).expect("the release parses");
    assert_eq!(release.version, craft_update::parse_version("0.22.7"), "a plain vX.Y.Z tag gives the version");
    assert_eq!(release.assets.len(), 2);
    for arch in [Arch::Arm64, Arch::X64] {
        assert!(pick_asset(&release, &[app.id], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]).is_none());
    }
}

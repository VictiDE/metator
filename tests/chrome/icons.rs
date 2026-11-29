use std::path::PathBuf;

use metator::chrome::icons::{DataDirs, Finder, IconImage, best, from_argb8888, letter, write_png};

#[test]
fn the_letter_is_the_app_ids_last_part() {
    assert_eq!(letter("org.kde.dolphin", "data"), "D");
    assert_eq!(letter("foot", ""), "F");
    assert_eq!(letter("", "über"), "Ü");
    assert_eq!(letter("org.gnome.", "x"), "G", "an empty last part is skipped");
    assert_eq!(letter("", ""), "");
}

#[test]
fn pixels_are_unpremultiplied() {
    // One pixel: blue 0x40, green 0x20, red 0x10 at alpha 0x80 (premultiplied).
    let rgba = from_argb8888(1, &[0x40, 0x20, 0x10, 0x80]).unwrap();
    assert_eq!(rgba, [0x20, 0x40, 0x80, 0x80]);
    // Transparent stays transparent; too few bytes is refused.
    assert_eq!(from_argb8888(1, &[9, 9, 9, 0]).unwrap(), [0, 0, 0, 0]);
    assert!(from_argb8888(2, &[0; 4]).is_none());
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("metator-icons-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_largest_picture_is_written_as_a_png() {
    let small = IconImage {
        size: 1,
        scale: 1,
        rgba: vec![255, 0, 0, 255],
    };
    let large = IconImage {
        size: 2,
        scale: 1,
        rgba: [0, 255, 0, 255].repeat(4),
    };
    let images = [small, large.clone()];
    assert_eq!(best(&images), Some(&large));
    let dir = scratch("png");
    let path = dir.join("w.png");
    write_png(&path, &large).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_app_ids_icon_comes_from_its_desktop_entry() {
    let dir = scratch("entries");
    let apps = dir.join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(
        apps.join("org.kde.dolphin.desktop"),
        "[Desktop Entry]\nName=Dolphin\nIcon=system-file-manager\n",
    )
    .unwrap();
    std::fs::write(
        apps.join("firefox.desktop"),
        "[Desktop Entry]\nIcon=firefox\nStartupWMClass=Navigator\n[Desktop Action new]\nIcon=other\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("icons/hicolor/48x48/apps")).unwrap();
    std::fs::write(dir.join("icons/hicolor/48x48/apps/thing.png"), "").unwrap();
    let mut finder = Finder::new(DataDirs(vec![dir.clone()]));
    assert_eq!(
        finder.for_app("org.kde.dolphin").as_deref(),
        Some("system-file-manager")
    );
    assert_eq!(
        finder.for_app("Navigator").as_deref(),
        Some("firefox"),
        "by StartupWMClass"
    );
    assert_eq!(
        finder.for_app("thing").as_deref(),
        Some("thing"),
        "an icon of the theme by that name"
    );
    assert_eq!(finder.for_app("nothing"), None);
    assert_eq!(finder.for_app(""), None);
    // A name a window gives is shown only if a theme has it.
    assert!(finder.exists("thing"));
    assert!(!finder.exists("longfoot"));
    assert!(!finder.exists(""));
    let _ = std::fs::remove_dir_all(&dir);
}

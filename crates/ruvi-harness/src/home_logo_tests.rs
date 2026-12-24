use super::*;

fn text(line: &[Span]) -> String {
    line.iter().map(|s| s.text.as_str()).collect()
}

fn names(config: &HomeConfig) -> Vec<String> {
    let frames = frames(config);
    frames.iter().map(|f| text(&f.name)).collect()
}

/// The frames of `docs/brand/guide/animation.gif`, up to its first blink.
#[test]
fn the_name_is_typed_then_forms_from_dots() {
    let names = names(&HomeConfig::default());
    let shown: Vec<&str> = names.iter().map(|n| n.trim_end()).collect();
    assert_eq!(shown[3..7], ["r", "ru", "ruv", "ruvi"]);
    let dots = shown.iter().position(|n| n.contains('⣿')).unwrap();
    assert_eq!(shown[dots + 1], "ruvi ⣾⡀");
    assert_eq!(shown[dots + 2], "ruvi ⣽⠄");
    assert_eq!(shown[dots + 3], "ruvi ⣻⡡⡀");
    assert_eq!(shown[dots + 7], "ruvi ⣯a⣷⡵⢂⡀");
    assert_eq!(shown[dots + 14], "ruvi ⣟arness");
    assert_eq!(shown[dots + 18], "ruvi ⣀arness");
    assert!(shown[dots + 22].ends_with("ruvi harness"));
}

/// It must end, lit on the h, whatever the settings are.
#[test]
fn it_stops_lit_on_the_h() {
    for blinks in [0, 3] {
        let config = HomeConfig {
            blinks,
            ..HomeConfig::default()
        };
        let frames = frames(&config);
        let last = frames.last().unwrap();
        assert_eq!(text(&last.name).trim_end(), "ruvi harness");
        assert_eq!(last.name[1].bg, Some(Style::Brand));
        assert_eq!(last.lasts, Duration::ZERO);
        let lit = frames.iter().filter(|f| f.name.len() == 4);
        let lit = lit.filter(|f| f.name[1].bg.is_some()).count();
        assert_eq!(lit, blinks as usize + 1);
    }
}

#[test]
fn without_the_animation_only_the_finished_name_shows() {
    let config = HomeConfig {
        animation: false,
        ..HomeConfig::default()
    };
    assert_eq!(names(&config), ["ruvi harness"]);
}

/// The logo is centered by its widest line, so no frame may be wider or
/// narrower than another.
#[test]
fn every_frame_has_the_same_width() {
    for name in names(&HomeConfig::default()) {
        assert_eq!(name.chars().count(), 12, "{name:?}");
    }
    let lines = logo(&[]);
    let marks = &lines[..MARK.len()];
    for line in marks {
        assert_eq!(text(line).chars().count(), DOTS_WIDTH + MARK_WIDTH);
    }
}

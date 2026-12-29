use serde_json::json;
use twinscp_core::commander::{Entry, Options, Panel, Tabs, format_size};

fn row(name: &str, size: u64, directory: bool) -> Entry {
    serde_json::from_value(json!({"name":name,"size":size,"modified":size,"date":"",
        "mode":if directory {0o040_755} else {0o100_644},"hidden":false,"permissions_known":true}))
    .unwrap()
}

fn names(panel: &Panel) -> Vec<&str> {
    (0..panel.count())
        .map(|i| panel.at(i).unwrap().name.as_str())
        .collect()
}

fn sample() -> Panel {
    let mut panel = Panel::default();
    panel.replace(
        vec![
            row("10.txt", 1, false),
            row("2.txt", 31, false),
            row("Data", 0, true),
            row(".profile", 8, false),
            row("архив", 0, true),
        ],
        true,
    );
    panel
}

#[test]
fn sort_filter_and_patch_keep_the_source_offsets() {
    let mut panel = sample();
    assert_eq!(names(&panel), ["..", "Data", "архив", "10.txt", "2.txt"]);
    assert_eq!(panel.summary(), "Папок: 2    Файлов: 2");
    assert_eq!(panel.selection().selected, Vec::<usize>::new());
    panel.select(3, false, false, false);
    let mut opts = Options {
        natural: true,
        ..Options::default()
    };
    panel.arrange(opts, 0, false);
    assert_eq!(names(&panel), ["..", "Data", "архив", "2.txt", "10.txt"]);
    assert_eq!(panel.cursor(), Some(4));
    assert_eq!(panel.selection().selected, [0]);
    opts.hidden = true;
    panel.arrange(opts, 1, true);
    assert_eq!(
        names(&panel),
        ["..", "Data", "архив", "2.txt", ".profile", "10.txt"]
    );
    panel.update(0, row("10.txt", 123, false));
    assert_eq!(panel.cursor(), Some(3));
    assert_eq!(panel.selection().preview, ["10.txt"]);
    panel.update(0, row("other", 400, false));
    assert_eq!(panel.at(3).unwrap().size, 123);
    panel.select(5, true, false, false);
    assert_eq!(panel.selection().selected, [0, 3]);
    panel.arrange(Options::default(), 0, false);
    assert_eq!(panel.selection().selected, [0]);
}

#[test]
fn extended_selection_preserves_anchor_and_ignores_parent() {
    let mut panel = sample();
    panel.select(0, false, false, false);
    panel.select(3, false, true, false);
    assert_eq!(panel.selection().selected, [2, 4, 0]);
    panel.select(2, true, false, false);
    assert_eq!(panel.selection().selected, [2, 0]);
    panel.select(4, true, false, true);
    assert_eq!(panel.selection().current, Some(1));
    assert!(panel.selection().regular);
    assert_eq!(panel.selection().preview, ["Data", "10.txt"]);
    panel.select(999, true, false, false);
    assert_eq!(panel.cursor(), Some(4));
    panel.select_all();
    assert_eq!(panel.selection().selected, [2, 4, 0, 1]);
    panel.replace(Vec::new(), false);
    assert_eq!(panel.cursor(), None);
    assert!(!panel.selection().chmod);
}

#[test]
fn filtering_the_current_row_never_extends_a_multi_selection() {
    let mut panel = Panel::default();
    panel.arrange(
        Options {
            hidden: true,
            ..Options::default()
        },
        0,
        false,
    );
    panel.replace(
        vec![row("a", 0, false), row("b", 0, false), row(".c", 0, false)],
        false,
    );
    panel.select(2, false, false, false);
    panel.select(0, true, false, false);
    panel.arrange(Options::default(), 0, false);
    assert_eq!(panel.selection().selected, [1]);
    assert_eq!(panel.selection().current, Some(1));
}

#[test]
fn file_metadata_and_sizes_match_the_commander() {
    let mut row = row("file", 0, false);
    assert_eq!(row.rights(), "rw-r--r--");
    row.permissions_known = false;
    assert_eq!(row.rights(), "—");
    assert_eq!(format_size(31, false), "31 B");
    assert_eq!(format_size(1024, false), "1.0 KB");
    assert_eq!(format_size(4_300, false), "4.2 KB");
    assert_eq!(format_size(u64::MAX, true), u64::MAX.to_string());
}

#[test]
fn tab_identity_survives_drag_switch_and_late_close() {
    let mut tabs = Tabs::default();
    assert_eq!(tabs.current(), 0);
    for id in [21, 8, 7] {
        assert!(tabs.open(id));
    }
    assert!(!tabs.open(8));
    tabs.cycle(false);
    assert_eq!(tabs.current(), 21);
    tabs.cycle(true);
    assert_eq!(tabs.current(), 7);
    assert!(tabs.move_to(7, 0));
    assert_eq!(tabs.current(), 7);
    assert_eq!(tabs.shutdown_order(), [21, 8, 7]);
    tabs.close(21);
    tabs.close(21);
    assert_eq!(tabs.current(), 7);
    tabs.close(7);
    assert_eq!(tabs.current(), 8);
    tabs.close(8);
    tabs.cycle(true);
    assert_eq!(tabs.current(), 0);
}

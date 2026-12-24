use super::Visit;

pub(super) const CAPTION: &str = "KWindowMultiTitleButtonGroup";

// WPS 文字、表格和演示共用 Qt 外壳。只沿顶部控件的容器下钻，不进入文档、表格或网页。
pub(super) fn visit(class: &str) -> Visit {
    match class {
        CAPTION => Visit::Caption,
        "KPromeHeaderBar" => Visit::Watch,
        // TabBar 含可供胶囊使用的空白；只取完整标签和操作按钮，不依赖悬停出现的关闭键。
        "KPromeTab" | "KPromeDocerTabButton" | "KPromeNewTabButton" | "KPromeTabFileListButton" => {
            Visit::Region
        }
        // 功能区自身的矩形包含菜单行和下方整块工具栏，折叠后使用它的新高度。
        "KxWpsRbTabWidget" | "KRbTabWidget" => Visit::Toolbar,
        "QWidget"
        | "QScrollArea"
        | "QSplitter"
        | "KPromeTabBar"
        | "KPromeTabBar2024"
        | "KPromeDockMainWindow"
        | "KPromeCentralArea"
        | "KPromeWpsPage"
        | "KPromeWindowContainerWidget"
        | "KxWpsMainWindow"
        | "KxEtMainWindow"
        | "KxWppMainWindow" => Visit::Children,
        _ => Visit::Skip,
    }
}

#[test]
fn office_lookalikes_do_not_enable_wps_or_block_the_empty_part_of_the_tab_bar() {
    use super::Adapter;
    for (class, exe) in [
        ("OpusApp", "wps.exe"),
        ("XLMAIN", "et.exe"),
        ("PP12FrameClass", "wpp.exe"),
    ] {
        let adapter = Adapter::candidate(&class.encode_utf16().collect::<Vec<_>>());
        assert_eq!(adapter, Adapter::Wps);
        assert!(adapter.matches(exe));
        assert!(!adapter.matches("winword.exe"));
    }
    assert!(matches!(visit("KPromeTabBar2024"), Visit::Children));
    assert!(matches!(visit("KPromeTab"), Visit::Region));
    assert!(matches!(visit("KxWpsRbTabWidget"), Visit::Toolbar));
    assert!(matches!(visit("KRbTabWidget"), Visit::Toolbar));
    assert!(matches!(visit("KxCefWebView"), Visit::Skip));
}

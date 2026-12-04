//! Shared document cards render subscriptions and overrides.
#[cfg(test)]
use super::{ProfilesPage, model::Document};

#[cfg(test)]
mod tests {
    use super::{Document, ProfilesPage};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, WindowOptions};
    #[gpui_kit::test]
    fn consecutive_override_commits_use_lifecycle_index_and_have_no_apply_button(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let service = crate::integration::Service::start(
            crate::storage::Repository::open(crate::storage::AppPaths::isolated(root.path()))
                .unwrap(),
        )
        .unwrap();
        cx.update(|cx| {
            crate::integration::init(service, None, cx);
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (window, page) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let session = cx.new(crate::session::Session::new);
                cx.new(|cx| ProfilesPage::new(true, session, window, cx))
            })
            .unwrap()
        });
        for enabled in [true, false, true] {
            let mut document = Document::new(7, super::super::model::DocumentKind::Yaml);
            document.enabled = enabled;
            let expected = super::super::store::values(&[document], None);
            cx.update(|cx| {
                crate::core::controller(cx).update(cx, |owner, cx| {
                    owner.publish_test_settings("override-index", expected.clone(), cx)
                });
            });
            cx.run_until_parked();
            window
                .update(cx, |_, window, cx| {
                    window.render_frame(cx);
                    assert_eq!(crate::integration::read("override-index", cx), expected);
                    assert_eq!(page.read(cx).documents[0].enabled, enabled);
                    assert!(window.try_find("apply-overrides").is_none());
                })
                .unwrap();
        }
        crate::integration::finish_test_services(cx);
    }
}

#[cfg(test)]
mod drag_tests {
    use super::{Document, ProfilesPage};
    use gpui_kit::component::WindowExt;
    use gpui_kit::test::{TestEventExt, TestWindowExt};
    use gpui_kit::{
        AppContext, Bounds, MouseButton, TestAppContext, WindowBounds, WindowOptions, point, px,
        size,
    };

    #[gpui_kit::test]
    fn native_row_drag_uses_the_hovered_half_and_skips_unchanged_order(cx: &mut TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        let root = tempfile::tempdir().unwrap();
        let service = crate::integration::Service::start(
            crate::storage::Repository::open(crate::storage::AppPaths::isolated(root.path()))
                .unwrap(),
        )
        .unwrap();
        cx.update(|cx| {
            crate::integration::init(service, None, cx);
            gpui_kit::init(cx);
            crate::ui::configure_theme(cx);
            cx.set_reduce_motion(true);
        });
        let (handle, page) = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(1000.), px(800.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    let session = cx.new(crate::session::Session::new);
                    cx.new(|cx| ProfilesPage::new(true, session, window, cx))
                },
            )
            .unwrap()
        });
        handle
            .update(cx, |_, window, cx| {
                page.update(cx, |page, cx| {
                    page.documents = (1..=3)
                        .map(|id| Document::new(id, super::super::model::DocumentKind::Yaml))
                        .collect();
                    for id in 1..=3 {
                        page.card_focus.insert(id, cx.focus_handle());
                    }
                    cx.notify();
                });
                window.render_frame(cx);
                let first = window.find(("profile-card", 1u64)).bounds();
                window.pointer_move(first.center(), None, cx);
                window.pointer_down(first.center(), MouseButton::Right, cx);
                window.pointer_up(first.center(), MouseButton::Right, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
                for label in ["编辑信息", "打开文件", "删除"] {
                    assert_eq!(window.find_all_by_label(label).len(), 1);
                }
                assert!(window.try_find_by_label("执行日志").is_none());
                window.press("escape", cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
                window.click(("document-menu", 1u64), cx);
                for label in ["编辑信息", "打开文件", "删除"] {
                    assert_eq!(window.find_all_by_label(label).len(), 1);
                }
                window.press("escape", cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
                let first = window.find(("profile-card", 1u64)).bounds();
                let second = window.find(("profile-card", 2u64)).bounds();
                assert_eq!(first.size, second.size);
                window.hover(("profile-card", 1u64), cx);
                assert_eq!(window.find(("profile-card", 1u64)).bounds(), first);
                let start = point(first.left() + px(12.), first.center().y);
                let before = point(second.left() + second.size.width / 4., second.center().y);
                let after = point(second.right() - second.size.width / 4., second.center().y);
                window.clear_notifications(cx);
                window.pointer_down(start, MouseButton::Left, cx);
                window.pointer_move(before, Some(MouseButton::Left), cx);
                window.pointer_move(before, Some(MouseButton::Left), cx);
                let line = window.find(("document-insertion", 2u64)).bounds();
                assert_eq!(line.left(), second.left());
                assert_eq!(line.size.width, crate::ui::theme::stroke::INSERTION);
                window.pointer_move(after, Some(MouseButton::Left), cx);
                let line = window.find(("document-insertion", 2u64)).bounds();
                assert_eq!(line.right(), second.right());
                window.pointer_move(before, Some(MouseButton::Left), cx);
                window.pointer_up(before, MouseButton::Left, cx);
                assert!(window.try_find(("document-insertion", 2u64)).is_none());
                assert!(page.read(cx).document_drop.is_none());
                assert!(crate::ui::notifications::current(window, cx).is_empty());
                window.drag(start, after, cx);
                assert!(page.read(cx).document_drop.is_none());
                // The UI test adapter has no lifecycle worker. A changed order reaches
                // submission and reports that real error; the unchanged order did not.
                assert_eq!(crate::ui::notifications::current(window, cx).len(), 1);
                assert!(!cx.has_active_drag());
            })
            .unwrap();
        crate::integration::finish_test_services(cx);
    }
}

//! One native notification list per window, painted above modal popups.
use gpui_kit::{
    base::{Root, RootPlugin, TOP_PRIORITY},
    component::notification::{Notification, NotificationList},
    *,
};
use std::time::{Duration, Instant};

struct LastError {
    message: String,
    at: Instant,
    count: u64,
    note: WeakEntity<Notification>,
}

pub(crate) fn show_error(message: String, window: &mut Window, cx: &mut App) {
    let Some(layer) = Root::read(window, cx).plugin::<ToastLayer>() else {
        return;
    };
    layer.update(cx, |layer, cx| {
        let now = cx.background_executor().now();
        let (note, count) = if let Some(last) = &layer.last_error
            && last.message == message
            && now.duration_since(last.at) < Duration::from_secs(2)
            && let Some(note) = last.note.upgrade()
            && layer.list.read(cx).notifications().contains(&note)
        {
            (note, last.count + 1)
        } else {
            let Some(note) = deliver_to(
                &layer.list,
                window,
                Notification::error(message.clone()).autohide(false),
                cx,
            ) else {
                return;
            };
            (note, 1)
        };
        note.update(cx, |note, cx| {
            // Native autohide is fixed at push time. Replacing the close callback
            // drops the prior timer without restarting the entrance transition.
            let expiry = std::cell::Cell::new(Some(cx.spawn_in(window, async move |owner, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let _ = owner.update_in(cx, |note, window, cx| note.dismiss(window, cx));
            })));
            let mut updated = std::mem::replace(note, Notification::new());
            if count > 1 {
                updated = updated.message(format!("{message}（x{count}）"));
            }
            *note = updated.on_close(move |_, _| {
                expiry.take();
            });
            cx.notify();
        });
        layer.last_error = Some(LastError {
            message,
            at: now,
            count,
            note: note.downgrade(),
        });
    });
}
struct ToastLayer {
    last_error: Option<LastError>,
    list: Entity<NotificationList>,
    _list_subscription: Subscription,
}
impl ToastLayer {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list = cx.new(|cx| NotificationList::new(window, cx));
        let subscription = cx.observe(&list, |_, _, cx| cx.notify());
        Self {
            last_error: None,
            list,
            _list_subscription: subscription,
        }
    }
}
impl RootPlugin for ToastLayer {}
impl Render for ToastLayer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        deferred(div().absolute().inset_0().child(self.list.clone())).with_priority(TOP_PRIORITY)
    }
}
pub(crate) fn init(cx: &mut App) {
    Root::register_plugin(cx, ToastLayer::new);
}
fn list(window: &Window, cx: &App) -> Option<Entity<NotificationList>> {
    Root::read(window, cx)
        .plugin::<ToastLayer>()
        .map(|layer| layer.read(cx).list.clone())
}
pub(crate) fn push(
    window: &mut Window,
    note: impl Into<Notification>,
    cx: &mut App,
) -> Option<Entity<Notification>> {
    deliver(window, note.into().autohide(true), cx)
}
/// Progress stays visible until the operation finishes.
pub(super) fn progress(
    window: &mut Window,
    note: Notification,
    cx: &mut App,
) -> Option<Entity<Notification>> {
    deliver(window, note.autohide(false), cx)
}
fn deliver(window: &mut Window, note: Notification, cx: &mut App) -> Option<Entity<Notification>> {
    let list = list(window, cx)?;
    deliver_to(&list, window, note, cx)
}
fn deliver_to(
    list: &Entity<NotificationList>,
    window: &mut Window,
    note: Notification,
    cx: &mut App,
) -> Option<Entity<Notification>> {
    let before = list.read(cx).notifications();
    list.update(cx, |list, cx| list.push(note, window, cx));
    list.read(cx)
        .notifications()
        .into_iter()
        .find(|note| !before.contains(note))
}
/// Undo remains available during the standard notification lifetime.
pub(crate) fn undo(
    window: &mut Window,
    message: impl Into<SharedString>,
    cx: &mut App,
    action: impl FnMut(&mut Window, &mut App) -> bool + 'static,
) -> Option<Entity<Notification>> {
    use gpui_kit::component::{Sizable, button::Button};
    let action = std::rc::Rc::new(std::cell::RefCell::new(Some(action)));
    push(
        window,
        Notification::new()
            .message(message)
            .action(move |_, _, cx| {
                let action = action.clone();
                let note = cx.weak_entity();
                Button::new("undo-action")
                    .icon(assets::IconName::Undo2)
                    .small()
                    .label("撤销")
                    .on_click(move |_, window, cx| {
                        let mut pending = action.borrow_mut();
                        if pending.as_mut().is_some_and(|action| action(window, cx)) {
                            *pending = None;
                            let _ = note.update(cx, |note, cx| note.dismiss(window, cx));
                        }
                    })
            }),
        cx,
    )
}
#[cfg(test)]
pub(crate) fn current(window: &Window, cx: &App) -> Vec<Entity<Notification>> {
    list(window, cx)
        .map(|list| list.read(cx).notifications())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{init, push, show_error};
    use gpui_kit::component::notification::Notification;
    use gpui_kit::component::{Theme, WindowExt, button::Button};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        Anchor, AppContext, Bounds, Context, IntoElement, ParentElement, Render, Styled,
        TestAppContext, Window, WindowBounds, WindowOptions, div, px, size,
    };
    use std::{cell::Cell, rc::Rc};
    struct Host;
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
    #[gpui_kit::test]
    fn repeated_errors_update_the_mounted_toast(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let (handle, _) =
            crate::ui::test_window(cx, WindowOptions::default(), |_, cx| cx.new(|_| Host));
        cx.update(|cx| cx.set_reduce_motion(true));
        let first = handle
            .update(cx, |_, window, cx| {
                show_error("same".into(), window, cx);
                super::current(window, cx)
            })
            .unwrap();
        assert_eq!(first.len(), 1);
        cx.run_until_parked();
        for _ in 0..3 {
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(1500));
            cx.run_until_parked();
            handle
                .update(cx, |_, window, cx| {
                    show_error("same".into(), window, cx);
                    assert_eq!(super::current(window, cx), first);
                })
                .unwrap();
            cx.run_until_parked();
        }
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(4));
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(super::current(window, cx), first);
                show_error("different".into(), window, cx);
                assert_eq!(super::current(window, cx).len(), 2);
            })
            .unwrap();
        cx.run_until_parked();
        for _ in 0..2 {
            cx.background_executor
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        }
        handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
                let remaining = super::current(window, cx);
                assert_eq!(remaining.len(), 1);
                assert_ne!(remaining, first);
            })
            .unwrap();
    }
    #[gpui_kit::test]
    fn ordinary_and_undo_toasts_expire_but_progress_remains(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            cx.set_reduce_motion(true);
        });
        let (handle, _) =
            crate::ui::test_window(cx, WindowOptions::default(), move |_, cx| cx.new(|_| Host));
        handle
            .update(cx, |_, window, cx| {
                push(window, Notification::info("普通消息"), cx);
                // Action() normally disables expiry; the application boundary overrides it.
                super::undo(window, "带撤销的消息", cx, |_, _| true);
                super::progress(window, Notification::info("进度"), cx);
                assert_eq!(super::current(window, cx).len(), 3);
                window.render_frame(cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(7));
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
            })
            .unwrap();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                assert_eq!(super::current(window, cx).len(), 1);
            })
            .unwrap();
    }
    #[gpui_kit::test]
    fn undo_action_remains_available_until_it_succeeds(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            cx.set_reduce_motion(true);
        });
        let (handle, _) =
            crate::ui::test_window(cx, WindowOptions::default(), move |_, cx| cx.new(|_| Host));
        let attempts = Rc::new(Cell::new(0));
        let calls = attempts.clone();
        handle
            .update(cx, |_, window, cx| {
                super::undo(window, "已恢复默认内容", cx, move |_, _| {
                    calls.set(calls.get() + 1);
                    calls.get() > 1
                });
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
                window.click("undo-action", cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                assert_eq!(super::current(window, cx).len(), 1);
                window.render_frame(cx);
                window.click("undo-action", cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(attempts.get(), 2);
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        handle
            .update(cx, |_, window, cx| {
                assert!(super::current(window, cx).is_empty());
            })
            .unwrap();
    }
    #[gpui_kit::test]
    fn top_center_toast_remains_clickable_above_an_open_dialog(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            cx.set_reduce_motion(true);
            Theme::update(cx, |theme| theme.notification.placement = Anchor::TopCenter);
        });
        let (handle, _) = crate::ui::test_window(
            cx,
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(1100.), px(800.)),
                ))),
                ..Default::default()
            },
            move |_, cx| cx.new(|_| Host),
        );
        let clicks = Rc::new(Cell::new(0));
        let count = clicks.clone();
        cx.update_window(handle, |_, window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
                dialog.title("编辑订阅").child("保留弹窗")
            });
            push(
                window,
                Notification::new().content(move |_, _, _| {
                    let count = count.clone();
                    Button::new("toast-layer-action")
                        .outline()
                        .w_full()
                        .label("通知动作")
                        .on_click(move |_, _, _| count.set(count.get() + 1))
                        .into_any_element()
                }),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let bounds = window.find("toast-layer-action").bounds();
            assert!((bounds.center().x - px(550.)).abs() < px(2.));
            assert!(bounds.top() < px(100.));
            window.click("toast-layer-action", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(clicks.get(), 1);
    }
}

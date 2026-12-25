use super::*;
use objc2::{AnyThread, DefinedClass, define_class, msg_send, rc::Retained, sel};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior, NSObject,
    ns_string,
};
use std::sync::atomic::{AtomicBool, Ordering};

struct Signal {
    locked: AtomicBool,
    send: mpsc::Sender<()>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[ivars = Signal]
    struct RnoteScreenObserver;

    impl RnoteScreenObserver {
        #[unsafe(method(screenLocked:))]
        fn screen_locked(&self, _notification: &NSNotification) {
            self.ivars().locked.store(true, Ordering::Release);
            let _ = self.ivars().send.try_send(());
        }
    }
);

pub(super) struct Screen {
    observer: Retained<RnoteScreenObserver>,
    _task: Task<()>,
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Vault>) -> Self {
        let (send, mut recv) = mpsc::channel(1);
        let object = RnoteScreenObserver::alloc().set_ivars(Signal {
            locked: AtomicBool::new(false),
            send,
        });
        let observer: Retained<RnoteScreenObserver> = unsafe { msg_send![super(object), init] };
        unsafe {
            NSDistributedNotificationCenter::defaultCenter()
                .addObserver_selector_name_object_suspensionBehavior(
                    &observer,
                    sel!(screenLocked:),
                    Some(ns_string!("com.apple.screenIsLocked")),
                    None,
                    NSNotificationSuspensionBehavior::DeliverImmediately,
                );
        }
        let task = cx.spawn(async move |this, cx| {
            if recv.recv().await.is_some()
                && let Ok(Some(w)) = this.read_with(cx, |v, _| v.windows().next())
            {
                w.update(cx, |w, cx| w.expire_secrets(cx));
            }
        });
        Self {
            observer,
            _task: task,
        }
    }

    #[cfg(test)]
    pub(super) fn simulate_lock(&self) {
        unsafe {
            let event = NSNotification::notificationWithName_object(
                ns_string!("com.apple.screenIsLocked"),
                None,
            );
            let _: () = msg_send![&*self.observer, screenLocked: &*event];
        }
    }

    pub(super) fn locked(&self) -> bool {
        self.observer.ivars().locked.load(Ordering::Acquire)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            NSDistributedNotificationCenter::defaultCenter().removeObserver(&self.observer);
        }
    }
}

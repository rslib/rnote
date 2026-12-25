use gpui_kit::AsyncApp;
use rnote_core::Hash;
use rnote_seal::{ExposeSecret, SecretString, Zeroizing};

type Bytes = Zeroizing<Vec<u8>>;

#[cfg(test)]
pub(crate) use fake::*;
#[cfg(not(test))]
pub(crate) use platform::*;

#[cfg(all(not(test), target_os = "macos"))]
mod platform {
    use super::*;

    pub(crate) async fn available(_: &AsyncApp) -> bool {
        true
    }

    pub(crate) async fn write(id: Hash, password: &SecretString, cx: &AsyncApp) -> Result<(), ()> {
        cx.update(|cx| {
            cx.write_credentials(
                &format!("rnote://main/{id}"),
                "rnote",
                password.expose_secret().as_bytes(),
            )
        })
        .await
        .map_err(|_| ())
    }

    pub(crate) async fn read(id: Hash, cx: &AsyncApp) -> Result<Option<Bytes>, ()> {
        cx.update(|cx| cx.read_credentials(&format!("rnote://main/{id}")))
            .await
            .map(|entry| entry.map(|(_, bytes)| Zeroizing::new(bytes)))
            .map_err(|_| ())
    }

    pub(crate) async fn delete(id: Hash, cx: &AsyncApp) -> Result<(), ()> {
        use gpui_apple::keychain::KeychainError;
        const ITEM_NOT_FOUND: i32 = -25300;
        match cx
            .update(|cx| cx.delete_credentials(&format!("rnote://main/{id}")))
            .await
        {
            Ok(()) => Ok(()),
            Err(e)
                if matches!(
                    e.downcast_ref::<KeychainError>(),
                    Some(KeychainError::Security {
                        status: ITEM_NOT_FOUND,
                        ..
                    })
                ) =>
            {
                Ok(())
            }
            Err(_) => Err(()),
        }
    }
}

#[cfg(all(not(test), target_os = "linux"))]
mod platform {
    use super::*;
    use oo7::Keyring;

    /// The first talk with the service computes keys, so all of it runs off the main thread.
    pub(crate) async fn available(cx: &AsyncApp) -> bool {
        let job = async { Keyring::new().await.is_ok() };
        cx.background_executor().spawn(job).await
    }

    async fn unlocked() -> Result<Keyring, ()> {
        let ring = Keyring::new().await.map_err(|_| ())?;
        ring.unlock().await.map_err(|_| ())?;
        Ok(ring)
    }

    fn attributes(id: Hash) -> [(&'static str, String); 2] {
        [("application", "rnote".into()), ("id", id.to_string())]
    }

    pub(crate) async fn write(id: Hash, password: &SecretString, cx: &AsyncApp) -> Result<(), ()> {
        let password = password.clone();
        let job = async move {
            let secret = password.expose_secret().as_bytes();
            let ring = unlocked().await?;
            ring.create_item("rnote main password", &attributes(id), secret, true)
                .await
                .map_err(|_| ())
        };
        cx.background_executor().spawn(job).await
    }

    pub(crate) async fn read(id: Hash, cx: &AsyncApp) -> Result<Option<Bytes>, ()> {
        let job = async move {
            let ring = unlocked().await?;
            let mut items = ring.search_items(&attributes(id)).await.map_err(|_| ())?;
            let Some(item) = items.pop() else {
                return Ok(None);
            };
            item.unlock().await.map_err(|_| ())?;
            let secret = item.secret().await.map_err(|_| ())?;
            Ok(Some(Zeroizing::new(secret.to_vec())))
        };
        cx.background_executor().spawn(job).await
    }

    pub(crate) async fn delete(id: Hash, cx: &AsyncApp) -> Result<(), ()> {
        let job = async move {
            let ring = unlocked().await?;
            ring.delete(&attributes(id)).await.map_err(|_| ())
        };
        cx.background_executor().spawn(job).await
    }
}

#[cfg(test)]
mod fake {
    use super::*;
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    use tokio::sync::oneshot;

    #[derive(Default, Clone)]
    pub(crate) struct Fake(pub Rc<RefCell<Calls>>);
    impl gpui_kit::Global for Fake {}

    #[derive(Default)]
    pub(crate) struct Calls {
        pub entries: HashMap<Hash, Bytes>,
        pub reads: usize,
        pub writes: usize,
        pub deletes: usize,
        pub unavailable: bool,
        pub locked: bool,
        pub fail_write: bool,
        pub fail_delete: bool,
        wait: Option<oneshot::Receiver<()>>,
    }

    impl Fake {
        pub fn wait(&self) -> oneshot::Sender<()> {
            let (tx, rx) = oneshot::channel();
            self.0.borrow_mut().wait = Some(rx);
            tx
        }

        async fn call(cx: &AsyncApp, count: impl FnOnce(&mut Calls)) -> Result<Self, ()> {
            let fake = cx.update(|cx| cx.global::<Fake>().clone());
            let wait = {
                let mut calls = fake.0.borrow_mut();
                count(&mut calls);
                if calls.unavailable || calls.locked {
                    return Err(());
                }
                calls.wait.take()
            };
            if let Some(wait) = wait {
                wait.await.map_err(|_| ())?;
            }
            Ok(fake)
        }
    }

    pub(crate) async fn available(cx: &AsyncApp) -> bool {
        cx.update(|cx| !cx.global::<Fake>().0.borrow().unavailable)
    }

    pub(crate) async fn write(id: Hash, password: &SecretString, cx: &AsyncApp) -> Result<(), ()> {
        let fake = Fake::call(cx, |c| c.writes += 1).await?;
        let mut calls = fake.0.borrow_mut();
        if calls.fail_write {
            return Err(());
        }
        calls.entries.insert(
            id,
            Zeroizing::new(password.expose_secret().as_bytes().to_vec()),
        );
        Ok(())
    }

    pub(crate) async fn read(id: Hash, cx: &AsyncApp) -> Result<Option<Bytes>, ()> {
        let fake = Fake::call(cx, |c| c.reads += 1).await?;
        Ok(fake.0.borrow().entries.get(&id).cloned())
    }

    pub(crate) async fn delete(id: Hash, cx: &AsyncApp) -> Result<(), ()> {
        let fake = Fake::call(cx, |c| c.deletes += 1).await?;
        let mut calls = fake.0.borrow_mut();
        if calls.fail_delete {
            return Err(());
        }
        calls.entries.remove(&id);
        Ok(())
    }
}

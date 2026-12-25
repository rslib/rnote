use super::*;
use rnote_client::proto::SecretText;
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct Relay {
    pub(super) apps: Arc<()>,
    replies: Mutex<HashMap<String, oneshot::Sender<Option<SecretText>>>>,
}

impl Relay {
    pub(super) fn answer(
        &self,
        id: String,
        text: Option<SecretText>,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        self.replies
            .lock()
            .unwrap()
            .remove(&id)
            .filter(|tx| !tx.is_closed())
            .ok_or_else(|| Error::Bad("this read has ended".into()))?
            .send(text)
            .map_err(|_| Error::Bad("this read has ended".into()))?;
        put(out, json!({}))
    }
}

impl ConnAgent<'_> {
    pub(super) async fn read_secret(
        &self,
        vault: Option<&str>,
        agent: String,
        keyed: bool,
        path: String,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let slot = self.engine.slot(vault).await?;
        let guard = slot.enter(&self.engine.stopping).await?;
        let busy = slot.gate_of_agents.ready(&slot.script).await?;
        let v = slot.vault.clone();
        let (id, path) = blocking(move || {
            let _guard = (guard, busy);
            v.rules.check_seen(&path)?;
            validate_ui_path(&v.root, &path)?;
            v.full(&path)?;
            if crate::fsutil::open_in_vault(&v.root, &path).is_err()
                || !crate::fsutil::is_spelled(&v.root, &path)
                || !v.exists_exact(&path)?
            {
                return Err(Error::NotFound(path));
            }
            Ok((registry::new_id()?, path))
        })
        .await?;
        if Arc::strong_count(&slot.relay.apps) == 1 {
            return Err(Error::NeedsApproval(
                "Open rnote and say yes, then read again.".into(),
            ));
        }
        let mut closed = slot.closed.subscribe();
        let (tx, rx) = oneshot::channel();
        slot.relay.replies.lock().unwrap().insert(id.clone(), tx);
        let _ = slot.vault.collab_events.send(Event::SecretRead {
            id: id.clone(),
            conn: self.conn,
            agent,
            keyed,
            path: path.clone(),
        });
        let result = tokio::select! {
            biased;
            _ = closed.wait_for(|c| *c) => Err(closing()),
            answer = rx => answer.map_err(|_| closing()),
            _ = tokio::time::sleep(std::time::Duration::from_secs(2)) =>
                Err(Error::NeedsApproval("The owner must say yes in rnote. Then read again.".into())),
        };
        slot.relay.replies.lock().unwrap().remove(&id);
        let text = result?.ok_or_else(|| {
            Error::Denied("The owner said no. Do not ask again until they tell you to.".into())
        })?;
        slot.vault.rules.check_seen(&path)?;
        let bytes = text.0.as_bytes();
        put_text(out, &path, rnote_core::hash(bytes), bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn closing_the_vault_cancels_a_waiting_read() {
        let data = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = "Diary.md.enc";
        std::fs::write(root.path().join(path), "armor").unwrap();
        let engine = Engine::new(data.path().into()).unwrap();
        let (name, entry) = engine.registry.lock().unwrap().open(root.path()).unwrap();
        let slot = engine.start_locked(name.clone(), entry).await.unwrap();
        let mut app = Stream::new(slot.clone(), None, &engine);
        let conn = ConnAgent {
            engine: &engine,
            conn: 1,
        };
        let mut out = Vec::new();
        let read = conn.read_secret(Some(&name), "agent".into(), false, path.into(), &mut out);
        let close = async {
            while !matches!(app.collab.recv().await.unwrap(), Event::SecretRead { .. }) {}
            slot.close().await;
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            tokio::join!(read, close)
        })
        .await
        .unwrap();
        assert!(matches!(result, Err(Error::Io(_))));
        assert!(out.is_empty());
    }
}

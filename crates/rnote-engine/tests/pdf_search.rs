use std::fs;
use std::sync::atomic::AtomicBool;

use rnote_engine::Vault;
use rnote_engine::index::Index;
use rusqlite::Connection;

fn build_pdf(pages: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");

    let mut offsets = vec![0usize];
    let mut push_obj = |id: usize, body: &str| {
        offsets.resize(offsets.len().max(id + 1), 0);
        offsets[id] = out.len();
        out.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };

    let kids = (0..pages.len())
        .map(|i| format!("{} 0 R", 4 + i * 2))
        .collect::<Vec<_>>()
        .join(" ");
    push_obj(1, "<< /Type /Catalog /Pages 2 0 R >>");
    push_obj(
        2,
        &format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
    );
    push_obj(3, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");

    for (i, text) in pages.iter().enumerate() {
        let page_id = 4 + i * 2;
        let content_id = page_id + 1;
        let escaped = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        let stream = if text.is_empty() {
            String::new()
        } else {
            format!("BT /F1 14 Tf 72 700 Td ({escaped}) Tj ET")
        };
        push_obj(
            page_id,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>"
            ),
        );
        push_obj(
            content_id,
            &format!(
                "<< /Length {} >>\nstream\n{stream}\nendstream",
                stream.len()
            ),
        );
    }

    let xref_offset = out.len();
    let total = offsets.len();
    out.extend_from_slice(format!("xref\n0 {total}\n0000000000 65535 f \n").as_bytes());
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {total} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

fn pdf_table_counts(db: &std::path::Path) -> (i64, i64, i64) {
    let c = Connection::open(db).unwrap();
    let files = c
        .query_row("SELECT count(*) FROM pdf_files", [], |r| r.get(0))
        .unwrap();
    let pages = c
        .query_row("SELECT count(*) FROM pdf_pages", [], |r| r.get(0))
        .unwrap();
    let fts = c
        .query_row("SELECT count(*) FROM pdf_fts", [], |r| r.get(0))
        .unwrap();
    (files, pages, fts)
}

fn pdf_status(db: &std::path::Path, path: &str) -> Option<String> {
    let c = Connection::open(db).unwrap();
    c.query_row(
        "SELECT pf.status FROM pdf_files pf JOIN files f ON f.id = pf.file WHERE f.path = ?1",
        [path],
        |r| r.get(0),
    )
    .ok()
}

#[test]
fn indexes_pdf_pages_and_searches_with_page_numbers() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("vault");
    let data = d.path().join("data");
    fs::create_dir_all(root.join("papers")).unwrap();
    fs::write(
        root.join("papers/sample.pdf"),
        build_pdf(&[
            "Introductory overview of checkpointing",
            "Detailed quantum telemetry analysis on page two",
        ]),
    )
    .unwrap();
    fs::write(root.join("note.md"), "# Note\ncheckpointing summary\n").unwrap();

    let v = Vault::open_for_test(&root, &data).unwrap();
    v.pass_quick().unwrap();
    let pending = v.index.pdfs_needing_index().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].path, "papers/sample.pdf");

    let stop = AtomicBool::new(false);
    assert_eq!(v.index_pending_pdfs(&stop).unwrap(), 1);
    assert!(v.index.pdfs_needing_index().unwrap().is_empty());
    assert_eq!(
        pdf_status(&data.join("index.db"), "papers/sample.pdf").as_deref(),
        Some("ok")
    );

    let hits = v.index.search(&root, "quantum", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "papers/sample.pdf");
    assert_eq!(hits[0].line, None);
    assert_eq!(hits[0].page, Some(2));
    assert!(
        hits[0]
            .snippet
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains("quantum")),
        "unexpected snippet: {:?}",
        hits[0].snippet
    );

    let json = serde_json::to_value(&hits[0]).unwrap();
    assert_eq!(json["page"], 2);

    let md_hits = v.index.search(&root, "checkpointing", 10).unwrap();
    assert_eq!(md_hits.len(), 2);
    let md_hit = md_hits.iter().find(|h| h.path == "note.md").unwrap();
    assert_eq!(md_hit.page, None);
    assert!(serde_json::to_value(md_hit).unwrap().get("page").is_none());
    let pdf_hit = md_hits
        .iter()
        .find(|h| h.path == "papers/sample.pdf")
        .unwrap();
    assert_eq!(pdf_hit.page, Some(1));

    assert_eq!(v.index.search(&root, "checkpointing", 1).unwrap().len(), 1);
}

#[test]
fn skips_unchanged_and_marks_empty_and_corrupt_pdfs() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("vault");
    let data = d.path().join("data");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("scan.pdf"), build_pdf(&["", "   "])).unwrap();
    fs::write(root.join("bad.pdf"), b"not a pdf").unwrap();
    fs::write(root.join("empty.pdf"), b"").unwrap();
    fs::write(root.join("good.pdf"), build_pdf(&["alpha beta"])).unwrap();

    let v = Vault::open_for_test(&root, &data).unwrap();
    v.pass_quick().unwrap();
    let stop = AtomicBool::new(false);
    assert_eq!(v.index_pending_pdfs(&stop).unwrap(), 4);
    assert!(v.index.pdfs_needing_index().unwrap().is_empty());
    assert_eq!(v.index_pending_pdfs(&stop).unwrap(), 0);

    let db = data.join("index.db");
    assert_eq!(pdf_status(&db, "scan.pdf").as_deref(), Some("no-text"));
    assert_eq!(pdf_status(&db, "empty.pdf").as_deref(), Some("no-text"));
    assert_eq!(pdf_status(&db, "bad.pdf").as_deref(), Some("error"));
    assert_eq!(pdf_status(&db, "good.pdf").as_deref(), Some("ok"));

    fs::write(root.join("good.pdf"), build_pdf(&["gamma delta longer"])).unwrap();
    let rec_id = v.observe("good.pdf").unwrap();
    assert!(
        rec_id.is_some(),
        "outside write to a PDF must emit a change record for live subscribers"
    );
    let pending = v.index.pdfs_needing_index().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].path, "good.pdf");

    assert_eq!(v.index_pending_pdfs(&stop).unwrap(), 1);
    assert!(v.index.search(&root, "alpha", 10).unwrap().is_empty());
    let hits = v.index.search(&root, "gamma", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, Some(1));
}

#[test]
fn remove_cleans_pdf_tables_and_put_rejects_missing_file_id() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("vault");
    let data = d.path().join("data");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("doc.pdf"),
        build_pdf(&["first unique token", "second unique token"]),
    )
    .unwrap();

    let v = Vault::open_for_test(&root, &data).unwrap();
    v.pass_quick().unwrap();
    v.index_pending_pdfs(&AtomicBool::new(false)).unwrap();

    let db = data.join("index.db");
    assert_eq!(pdf_table_counts(&db), (1, 2, 2));

    v.index
        .put_pdf_pages(
            999_999,
            "ghost.pdf",
            10,
            10,
            "ok",
            &[(1, "ghost".to_string())],
        )
        .unwrap();
    assert_eq!(pdf_table_counts(&db), (1, 2, 2));
    assert!(v.index.search(&root, "ghost", 10).unwrap().is_empty());

    v.index.remove(&["doc.pdf".to_string()]).unwrap();
    assert_eq!(pdf_table_counts(&db), (0, 0, 0));
    assert!(v.index.search(&root, "unique", 10).unwrap().is_empty());

    let c = Connection::open(&db).unwrap();
    c.execute(
        "INSERT INTO pdf_fts(pdf_fts, rank) VALUES('integrity-check', 1)",
        [],
    )
    .unwrap();
    drop(c);

    drop(v);
    let _reopened = Index::open(&db).unwrap();
    assert_eq!(pdf_table_counts(&db), (0, 0, 0));
}

#[test]
fn reused_file_id_cannot_attach_deleted_pdf_text_to_another_file() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("vault");
    let data = d.path().join("data");
    fs::create_dir_all(root.join("secret")).unwrap();
    fs::write(root.join("secret/a.pdf"), build_pdf(&["topsecret"])).unwrap();

    let v = Vault::open_for_test(&root, &data).unwrap();
    v.pass_quick().unwrap();
    let pending = v.index.pdfs_needing_index().unwrap();
    assert_eq!(pending.len(), 1);
    let old = &pending[0];

    // Delete the secret PDF and create a public note that reuses its SQLite row id.
    fs::remove_file(root.join("secret/a.pdf")).unwrap();
    v.index.remove(&["secret/a.pdf".to_string()]).unwrap();
    fs::write(root.join("public.md"), "# Public\nhello\n").unwrap();
    v.observe("public.md").unwrap();
    let new_id: u32 = Connection::open(data.join("index.db"))
        .unwrap()
        .query_row("SELECT id FROM files WHERE path = 'public.md'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(new_id, old.id);

    // A stale write from the old extraction must be ignored even if the id was reused.
    v.index
        .put_pdf_pages(
            old.id,
            &old.path,
            old.size,
            old.mtime_ns,
            "ok",
            &[(1, "topsecret".to_string())],
        )
        .unwrap();

    assert!(v.index.search(&root, "topsecret", 10).unwrap().is_empty());
    assert_eq!(pdf_table_counts(&data.join("index.db")), (0, 0, 0));
}

#[test]
fn filters_and_keep_predicate_apply_to_pdf_hits() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("vault");
    let data = d.path().join("data");
    fs::create_dir_all(root.join("papers")).unwrap();
    fs::create_dir_all(root.join("secret")).unwrap();
    fs::write(
        root.join("papers/attn.pdf"),
        build_pdf(&[
            "neural attention one",
            "neural attention two",
            "neural attention three",
            "neural attention four",
        ]),
    )
    .unwrap();
    fs::write(
        root.join("papers/other.pdf"),
        build_pdf(&["neural draft excluded"]),
    )
    .unwrap();
    fs::write(
        root.join("secret/hidden.pdf"),
        build_pdf(&["neural confidential"]),
    )
    .unwrap();
    fs::write(root.join("notes.md"), "neural #hpc\n").unwrap();

    let v = Vault::open_for_test(&root, &data).unwrap();
    v.pass_quick().unwrap();
    v.index_pending_pdfs(&AtomicBool::new(false)).unwrap();

    let per_pdf = v.index.search(&root, "neural file:attn", 10).unwrap();
    assert_eq!(per_pdf.len(), 3);
    assert!(per_pdf.iter().all(|h| h.path == "papers/attn.pdf"));

    let path_hits = v
        .index
        .search(&root, "neural path:papers -draft", 10)
        .unwrap();
    assert!(path_hits.iter().all(|h| h.path == "papers/attn.pdf"));
    assert_eq!(path_hits.len(), 3);

    let keep = |p: &str| !p.starts_with("secret/");
    let kept = v
        .index
        .search_where(&root, "neural", 20, Some(&keep))
        .unwrap();
    assert!(kept.iter().all(|h| !h.path.starts_with("secret/")));
    assert!(kept.iter().any(|h| h.path == "papers/attn.pdf"));

    assert!(
        v.index
            .search(&root, "neural tag:#hpc", 10)
            .unwrap()
            .iter()
            .all(|h| h.path == "notes.md")
    );
    assert!(
        v.index
            .search(&root, "neural prop:status=todo", 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        v.index
            .search(&root, "neural line:(neural attention)", 10)
            .unwrap()
            .is_empty()
    );
    let neg_line = v
        .index
        .search(&root, "neural path:papers -line:(neural draft)", 10)
        .unwrap();
    assert!(neg_line.iter().all(|h| h.path == "papers/attn.pdf"));
    assert_eq!(neg_line.len(), 3);

    // Cross-page -line exclusion removes the entire PDF when another page matches.
    let neg_cross = v
        .index
        .search(&root, "neural path:papers -line:(attention four)", 10)
        .unwrap();
    assert!(neg_cross.iter().all(|h| h.path != "papers/attn.pdf"));
}

#[test]
fn highlights_sidecar_is_tracked_as_text_without_polluting_note_search_and_moves_with_pdf() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("vault");
    let data = d.path().join("data");
    fs::create_dir_all(root.join("papers")).unwrap();
    let pdf_rel = "papers/sample.pdf";
    let side_rel = rnote_pdf::sidecar_path(pdf_rel);
    assert_eq!(side_rel, "papers/.sample.pdf.highlights.json");

    fs::write(root.join(pdf_rel), build_pdf(&["quantum sample"])).unwrap();
    let v = Vault::open_for_test(&root, &data).unwrap();
    v.pass_quick().unwrap();

    let payload = r#"{"version":1,"highlights":[{"id":"hl-abcdef","page":1,"kind":"text","color":"yellow","rects":[[0.1,0.1,0.2,0.03]],"quote":"uniquesidecartoken"}]}"#;
    let who = rnote_engine::Who::app();
    v.create(&side_rel, payload.as_bytes(), &who).unwrap();

    let (bytes, _) = v.read(&side_rel, &who).unwrap();
    assert_eq!(bytes, payload.as_bytes());
    assert!(
        v.index
            .search(&root, "uniquesidecartoken", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(v.history(Some(&side_rel), 10, &who).unwrap().len(), 1);

    let clash_pdf = "papers/clash.pdf";
    let clash_side = rnote_pdf::sidecar_path(clash_pdf);
    fs::write(root.join(&clash_side), b"existing").unwrap();
    assert!(v.rename(pdf_rel, clash_pdf, &who).is_err());
    assert!(root.join(pdf_rel).exists());
    assert!(root.join(&side_rel).exists());
    fs::remove_file(root.join(&clash_side)).unwrap();

    let moved_pdf = "papers/renamed.pdf";
    let moved_side = rnote_pdf::sidecar_path(moved_pdf);
    assert_eq!(moved_side, "papers/.renamed.pdf.highlights.json");
    v.rename(pdf_rel, moved_pdf, &who).unwrap();

    assert!(!root.join(&side_rel).exists());
    assert!(root.join(&moved_side).exists());
    assert_eq!(fs::read_to_string(root.join(&moved_side)).unwrap(), payload);

    let mv_rec = v
        .history(Some(moved_pdf), 10, &who)
        .unwrap()
        .into_iter()
        .find(|r| r.group.is_some())
        .expect("rename record");
    v.rollback(mv_rec.id, &who).unwrap();
    assert!(root.join(&side_rel).exists());
    assert!(!root.join(&moved_side).exists());
}

#[test]
fn deleting_a_pdf_also_deletes_its_sidecar_and_rollback_restores_both() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("vault");
    let data = d.path().join("data");
    fs::create_dir_all(root.join("papers")).unwrap();
    let pdf_rel = "papers/sample.pdf";
    let side_rel = rnote_pdf::sidecar_path(pdf_rel);
    let pdf_bytes = build_pdf(&["quantum sample"]);
    let payload = r#"{"version":1,"highlights":[{"id":"hl-abcdef","page":1,"kind":"text","color":"yellow","rects":[[0.1,0.1,0.2,0.03]],"quote":"quantum"}]}"#;
    let who = rnote_engine::Who::app();

    fs::write(root.join(pdf_rel), &pdf_bytes).unwrap();
    let v = Vault::open_for_test(&root, &data).unwrap();
    v.pass_quick().unwrap();
    v.create(&side_rel, payload.as_bytes(), &who).unwrap();
    assert!(root.join(pdf_rel).exists());
    assert!(root.join(&side_rel).exists());

    let del = v.delete(pdf_rel, None, &who).unwrap();
    assert_eq!(
        fs::read(data.join("test-trash/sample.pdf")).unwrap(),
        pdf_bytes
    );
    assert_eq!(fs::read_dir(data.join("test-trash")).unwrap().count(), 1);
    assert!(!root.join(pdf_rel).exists());
    assert!(!root.join(&side_rel).exists());
    assert!(v.index.file(pdf_rel).unwrap().is_none());
    assert!(v.index.file(&side_rel).unwrap().is_none());

    let pdf_rec = v
        .history
        .get(del.record)
        .unwrap()
        .expect("pdf delete record");
    let group = pdf_rec.group.expect("grouped delete");
    let side_rec = v
        .history(Some(&side_rel), 10, &who)
        .unwrap()
        .into_iter()
        .next()
        .expect("sidecar delete record");
    assert_eq!(side_rec.group, Some(group));

    v.rollback(del.record, &who).unwrap();
    assert_eq!(fs::read(root.join(pdf_rel)).unwrap(), pdf_bytes);
    assert_eq!(fs::read_to_string(root.join(&side_rel)).unwrap(), payload);
    assert!(v.index.file(pdf_rel).unwrap().is_some());
    assert!(v.index.file(&side_rel).unwrap().is_some());

    let bare_pdf = "papers/bare.pdf";
    fs::write(root.join(bare_pdf), build_pdf(&["no sidecar"])).unwrap();
    v.observe(bare_pdf).unwrap();
    let bare_del = v.delete(bare_pdf, None, &who).unwrap();
    assert!(!root.join(bare_pdf).exists());
    assert_eq!(v.history.get(bare_del.record).unwrap().unwrap().group, None);
}

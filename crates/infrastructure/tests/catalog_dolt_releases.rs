//! An entity's configuration releases on an ephemeral Dolt (core decision
//! 0096): an empty catalog takes the first release on `main`; the next is
//! a draft where a file changed only by the release is the release's, one
//! changed only here stays, one changed on both sides is a conflict kept as
//! here until chosen; approving merges it and tags `main` before; a
//! restore puts back what `main` had. Synthetic rules only.

use infrastructure::catalog_dolt::{DatasetImport, DoltCatalog, Merged};

const DB: &str = "tenant_a";
const AUTHOR: &str = "Configuration <configuration@example.org>";

fn mapping() -> String {
    "dataset: loans\nsource: loans\nkey: [id]\nfields:\n  id: { column: ID, type: text }\n".into()
}

/// A release of `loans` with these rules files.
async fn release(catalog: &DoltCatalog, files: &[(&str, &str)], message: &str) -> String {
    let rules: Vec<(String, String)> = files
        .iter()
        .map(|(f, b)| ((*f).to_string(), (*b).to_string()))
        .collect();
    let m = mapping();
    let import = DatasetImport {
        dataset: "loans",
        description: None,
        mapping: &m,
        rules: &rules,
    };
    catalog
        .write_upstream(DB, &[import], AUTHOR, message)
        .await
        .unwrap()
}

async fn body(catalog: &DoltCatalog, reference: &str, file: &str) -> Option<String> {
    let files = catalog.files_at(DB, reference, "loans").await.unwrap()?;
    files
        .rules
        .into_iter()
        .find(|(f, _)| f == file)
        .map(|(_, b)| b)
}

#[tokio::test]
async fn releases_land_merge_per_file_and_restore() {
    let dolt = testkit::spawn_dolt().await;
    dolt.create_database(DB).await;
    let catalog = DoltCatalog::new(&dolt.url);

    // 0.1.0 on an empty catalog: straight to main.
    release(
        &catalog,
        &[("a.yaml", "a1"), ("b.yaml", "b1"), ("c.yaml", "c1")],
        "configuration 0.1.0",
    )
    .await;
    let Merged::Merged(first) = catalog
        .upstream_to_main(DB, "0.1.0", AUTHOR, "configuration 0.1.0")
        .await
        .unwrap()
    else {
        panic!("the first release lands on main");
    };
    assert_eq!(
        body(&catalog, "main", "a.yaml").await.as_deref(),
        Some("a1")
    );

    // Edited here: b and c.
    let rules = vec![
        ("a.yaml".to_string(), "a1".to_string()),
        ("b.yaml".to_string(), "b-here".to_string()),
        ("c.yaml".to_string(), "c-here".to_string()),
    ];
    let m = mapping();
    let both = DatasetImport {
        dataset: "loans",
        description: None,
        mapping: &m,
        rules: &rules,
    };
    catalog.import(DB, &both, AUTHOR).await.unwrap();

    // 0.2.0 changes a (only upstream) and c (both).
    release(
        &catalog,
        &[("a.yaml", "a2"), ("b.yaml", "b1"), ("c.yaml", "c2")],
        "configuration 0.2.0",
    )
    .await;
    let (_, conflicts) = catalog
        .release_draft(DB, "0.2.0", AUTHOR, "configuration 0.2.0")
        .await
        .unwrap();
    let names: Vec<(&str, &str)> = conflicts
        .iter()
        .map(|c| (c.dataset.as_str(), c.file.as_str()))
        .collect();
    assert_eq!(names, [("loans", "c.yaml")]);
    assert_eq!(conflicts[0].local.as_deref(), Some("c-here"));
    assert_eq!(conflicts[0].release.as_deref(), Some("c2"));
    let draft = "config/release-0.2.0";
    assert_eq!(body(&catalog, draft, "a.yaml").await.as_deref(), Some("a2"));
    assert_eq!(
        body(&catalog, draft, "b.yaml").await.as_deref(),
        Some("b-here")
    );
    assert_eq!(
        body(&catalog, draft, "c.yaml").await.as_deref(),
        Some("c-here")
    );
    assert_eq!(
        body(&catalog, "main", "a.yaml").await.as_deref(),
        Some("a1")
    );

    // The steward takes the release's c, then approves.
    catalog
        .resolve_release_file(DB, "0.2.0", "loans", "c.yaml", Some("c2"), AUTHOR)
        .await
        .unwrap()
        .unwrap();
    let Merged::Merged(landed) = catalog
        .approve_release(DB, "0.2.0", AUTHOR, "configuration 0.2.0 approved")
        .await
        .unwrap()
    else {
        panic!("the draft merges");
    };
    assert_ne!(landed, first);
    assert_eq!(
        body(&catalog, "main", "a.yaml").await.as_deref(),
        Some("a2")
    );
    assert_eq!(
        body(&catalog, "main", "b.yaml").await.as_deref(),
        Some("b-here")
    );
    assert_eq!(
        body(&catalog, "main", "c.yaml").await.as_deref(),
        Some("c2")
    );
    assert!(
        catalog
            .files_at(DB, draft, "loans")
            .await
            .unwrap()
            .is_none(),
        "the draft is gone"
    );

    restore_and_discard(&catalog, &landed).await;
}

/// Restored by a forward commit; a draft discarded leaves `main` as it is.
async fn restore_and_discard(catalog: &DoltCatalog, landed: &str) {
    // Restored: what main had before 0.2.0, by a forward commit.
    catalog
        .restore_release(DB, "0.2.0", landed, AUTHOR)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(body(catalog, "main", "a.yaml").await.as_deref(), Some("a1"));
    assert_eq!(
        body(catalog, "main", "c.yaml").await.as_deref(),
        Some("c-here")
    );

    // A draft discarded leaves main as it is.
    release(catalog, &[("a.yaml", "a3")], "configuration 0.3.0").await;
    catalog
        .release_draft(DB, "0.3.0", AUTHOR, "configuration 0.3.0")
        .await
        .unwrap();
    assert!(catalog.discard(DB, "config/release-0.3.0").await.unwrap());
    assert_eq!(body(catalog, "main", "a.yaml").await.as_deref(), Some("a1"));
}

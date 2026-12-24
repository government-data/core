use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::updates::tests::MemoryMaintenance;
use crate::updates::{InLanguages, InstalledModule, ModuleMenu, UpdatesService};

fn frame(value: serde_json::Value) -> MenuFrame {
    serde_json::from_value(value).unwrap()
}

/// A theme block with `follow` in it.
fn theme(follow: serde_json::Value) -> MenuFrame {
    frame(json!({ "theme": follow }))
}

#[test]
fn the_blocks_the_modules_declare_are_taken() {
    let lake = frame(json!({
        "theme": { "storage": { "active_theme": "{theme}" } },
        "lang": { "storage": { "i18n_redirected": "{lang}", "lang": "{lang}" }, "reload": true },
    }));
    let preferences = frame(json!({
        "theme": { "request": { "method": "PATCH", "path": "api/user/preferences",
                                "body": { "theme": "{theme}" } }, "reload": true },
        "lang": { "values": { "es": "es-ES", "en": "en-US" },
                  "request": { "method": "PATCH", "path": "api/user/preferences",
                               "body": { "language": "{lang}" } }, "reload": true },
    }));
    let session = frame(json!({
        "theme": { "values": { "light": "default" },
                   "storage": { "superset-theme-mode": "{theme}" }, "reload": true },
        "lang": { "request": { "method": "GET", "path": "lang/{lang}" }, "reload": true },
    }));
    for f in [lake, preferences, session, MenuFrame::default()] {
        assert!(is_valid(&f), "{f:?}");
    }
}

#[test]
fn a_storage_key_is_short_plain_and_not_the_cores() {
    let with_key = |key: &str| is_valid(&theme(json!({ "storage": { key: "{theme}" } })));
    assert!(with_key("a.b:c_d-1"));
    for bad in [
        "starlight-theme",
        "orq.lang",
        "qd.theme",
        "",
        "a b",
        "a/b",
        &"k".repeat(65),
    ] {
        assert!(!with_key(bad), "{bad}");
    }
    let five: BTreeMap<String, String> = (0..5).map(|i| (format!("k{i}"), "x".into())).collect();
    assert!(!is_valid(&theme(json!({ "storage": five }))));
}

#[test]
fn a_block_takes_only_its_own_placeholder() {
    let with_value = |v: &str| is_valid(&theme(json!({ "storage": { "k": v } })));
    assert!(with_value("{theme}"));
    assert!(with_value("x-{theme}-{theme}"));
    assert!(with_value(""));
    for bad in [
        "{lang}",
        "{user}",
        "{theme",
        "theme}",
        "{}",
        "{{theme}}",
        "a\nb",
    ] {
        assert!(!with_value(bad), "{bad}");
    }
    assert!(!with_value(&"x".repeat(201)));
    let lang = |path: &str| {
        let request = json!({ "method": "GET", "path": path });
        is_valid(&frame(json!({ "lang": { "request": request } })))
    };
    assert!(lang("lang/{lang}"));
    assert!(!lang("lang/{theme}"));
}

#[test]
fn values_map_the_shells_own_values() {
    assert!(is_valid(&theme(
        json!({ "values": { "light": "default", "dark": "dark" } })
    )));
    assert!(!is_valid(&theme(json!({ "values": { "auto": "system" } }))));
    assert!(!is_valid(&theme(json!({ "values": { "es": "es-ES" } }))));
    assert!(!is_valid(&theme(json!({ "values": { "light": "" } }))));
    let lang = |values| frame(json!({ "lang": { "values": values } }));
    assert!(is_valid(&lang(json!({ "es": "es-ES", "en": "en-US" }))));
    assert!(!is_valid(&lang(json!({ "fr": "fr-FR" }))));
}

#[test]
fn a_request_stays_under_the_route() {
    let with = |method: &str, path: &str| {
        is_valid(&theme(
            json!({ "request": { "method": method, "path": path } }),
        ))
    };
    assert!(with("POST", "api/user/preferences"));
    assert!(with("GET", "set?mode={theme}&x=1,y+z~"));
    for bad in [
        "/api",
        "../api",
        "a/../b",
        "a//b",
        "a\\b",
        "https://evil.test/x",
        "a b",
        "a%2e",
        "a#b",
        "a?..",
        "a:b",
        "{user}",
        "",
    ] {
        assert!(!with("PUT", bad), "{bad}");
    }
    assert!(!with("DELETE", "api"));
    assert!(!with("get", "api"));
    let body = |b| theme(json!({ "request": { "method": "PUT", "path": "x", "body": b } }));
    assert!(is_valid(&body(json!({ "theme": "{theme}" }))));
    assert!(!is_valid(&body(json!({ "theme": "{secret}" }))));
}

fn docs(frame: serde_json::Value) -> InstalledModule {
    let text = |t: &str| InLanguages {
        en: t.into(),
        es: t.into(),
    };
    let menu = json!({ "label": text("Guide"), "path": text("/docs/"), "frame": frame });
    InstalledModule {
        internal_hosts: Vec::new(),
        capabilities: Vec::new(),
        name: "docs".into(),
        version: "1.0.0".into(),
        drain_path: None,
        route_path: Some("/docs".into()),
        menu: Some(serde_json::from_value::<ModuleMenu>(menu).unwrap()),
        permissions: None,
        provides: Vec::new(),
        roles: Vec::new(),
        declared_roles: None,
        removal_path: None,
        events: None,
    }
}

#[tokio::test]
async fn an_invalid_frame_is_dropped_and_the_entry_kept() {
    let service = UpdatesService::new(Arc::new(MemoryMaintenance::default()));
    let good = docs(json!({ "lang": { "storage": { "lang": "{lang}" }, "reload": true } }));
    service.set_modules(vec![good.clone()]).await.unwrap();
    assert_eq!(
        service.installed_modules().await.unwrap(),
        std::slice::from_ref(&good)
    );
    let menu = good.menu.as_ref().unwrap();
    assert!(menu.frame.as_ref().unwrap().lang.as_ref().unwrap().reload);

    for bad in [
        json!({ "theme": { "storage": { "starlight-theme": "{theme}" } } }),
        json!({ "theme": { "request": { "method": "GET", "path": "../api" } } }),
        json!({ "theme": "not a block" }),
    ] {
        service.set_modules(vec![docs(bad)]).await.unwrap();
        let kept = service.installed_modules().await.unwrap();
        let menu = kept[0].menu.as_ref().expect("the entry is kept");
        assert_eq!(menu.label.en, "Guide");
        assert!(menu.frame.is_none(), "the frame is dropped");
    }
}

#[tokio::test]
async fn an_invalid_bar_is_dropped_and_the_rest_of_the_frame_kept() {
    let service = UpdatesService::new(Arc::new(MemoryMaintenance::default()));
    let theme = json!({ "storage": { "active_theme": "{theme}" } });
    let good_bar = json!({ "selector": "header:not(.page-header)",
                           "hide": ["header:not(.page-header) > :last-child"], "room": 10 });
    service
        .set_modules(vec![docs(json!({ "theme": theme, "bar": good_bar }))])
        .await
        .unwrap();
    let kept = service.installed_modules().await.unwrap();
    let bar = kept[0]
        .menu
        .as_ref()
        .unwrap()
        .frame
        .as_ref()
        .unwrap()
        .bar
        .as_ref();
    assert_eq!(bar.unwrap().room, Some(10));

    for bad in [
        json!({ "selector": "a, b" }),
        json!({ "selector": "header", "room": 17 }),
        json!({ "selector": "header", "room": 300 }),
        json!({ "selector": "header", "hide": ["a::after"] }),
        json!({ "selector": "header", "hide": vec![".x"; 9] }),
        json!({ "hide": [".x"] }),
        json!("header"),
    ] {
        service
            .set_modules(vec![docs(json!({ "theme": theme, "bar": bad }))])
            .await
            .unwrap();
        let kept = service.installed_modules().await.unwrap();
        let frame = kept[0].menu.as_ref().unwrap().frame.as_ref();
        let frame = frame.expect("the rest of the frame is kept");
        assert!(frame.bar.is_none(), "the bar is dropped: {bad}");
        assert!(frame.theme.is_some());
    }
}

#[test]
fn transient_parameters_are_names_and_few() {
    let with = |names: serde_json::Value| is_valid(&frame(json!({ "transient": names })));
    assert!(with(json!(["timezone", "var-a.b_c"])));
    assert!(!with(json!(["a b"])));
    assert!(!with(json!([""])));
    assert!(!with(json!(["a=b"])));
    assert!(!with(json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"])));
    let kept = frame(json!({ "transient": ["timezone"] }));
    assert_eq!(
        serde_json::to_value(&kept).unwrap(),
        json!({ "transient": ["timezone"] })
    );
}

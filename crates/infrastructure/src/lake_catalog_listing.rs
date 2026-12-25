//! The lake listed from its Iceberg REST catalog (decision 0043; decision
//! 0090, ruling 126): its namespaces (`GET <catalog>/v1/<prefix>/namespaces`)
//! and a table's columns from its metadata's current schema (the same `GET
//! …/tables/<t>` a table's place is read from). Names and types only, never
//! a data file.

use crate::lake_catalog::TableLookup;
use sigv4::encode;

impl TableLookup {
    /// The warehouse's top-level namespaces, all pages.
    pub async fn namespaces(&self, warehouse: &str, policy: &str) -> Result<Vec<String>, String> {
        let creds = self.credentials("catalog", policy).await?;
        let url = format!("{}/namespaces", self.catalog_base(&creds, warehouse).await?);
        let mut names = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let query: Vec<(&str, &str)> = match &token {
                Some(t) => vec![("pageToken", t.as_str())],
                None => Vec::new(),
            };
            let res = self
                .send_as(&creds, "GET", &url, &query, Vec::new(), true)
                .await?;
            if res.status().as_u16() != 200 {
                return Err(format!(
                    "catalog refused the namespaces ({})",
                    res.status().as_u16()
                ));
            }
            let body: serde_json::Value = res.json().await.map_err(|e| format!("catalog: {e}"))?;
            names.extend(namespace_names(&body));
            match body["next-page-token"].as_str().filter(|t| !t.is_empty()) {
                Some(t) => token = Some(t.to_string()),
                None => return Ok(names),
            }
        }
    }

    /// The table's columns, name and type in order, from its current
    /// schema; `None` if there is no such table.
    pub async fn columns(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
        policy: &str,
    ) -> Result<Option<Vec<(String, String)>>, String> {
        let creds = self.credentials("catalog", policy).await?;
        let url = format!(
            "{}/namespaces/{}/tables/{}",
            self.catalog_base(&creds, warehouse).await?,
            encode(namespace, false),
            encode(table, false)
        );
        let res = self
            .send_as(&creds, "GET", &url, &[], Vec::new(), true)
            .await?;
        match res.status().as_u16() {
            200 => {}
            404 => return Ok(None),
            status => return Err(format!("catalog refused ({status})")),
        }
        let body: serde_json::Value = res.json().await.map_err(|e| format!("catalog: {e}"))?;
        current_columns(&body["metadata"])
            .map(Some)
            .ok_or_else(|| "catalog: no current schema".to_string())
    }
}

impl TableLookup {
    /// The table's metadata as the catalog serves it; `None` if there is
    /// no such table.
    pub async fn metadata(
        &self,
        warehouse: &str,
        namespace: &str,
        table: &str,
        policy: &str,
    ) -> Result<Option<serde_json::Value>, String> {
        let creds = self.credentials("catalog", policy).await?;
        let url = format!(
            "{}/namespaces/{}/tables/{}",
            self.catalog_base(&creds, warehouse).await?,
            encode(namespace, false),
            encode(table, false)
        );
        let res = self
            .send_as(&creds, "GET", &url, &[], Vec::new(), true)
            .await?;
        match res.status().as_u16() {
            200 => {}
            404 => return Ok(None),
            status => return Err(format!("catalog refused ({status})")),
        }
        let mut body: serde_json::Value = res.json().await.map_err(|e| format!("catalog: {e}"))?;
        Ok(Some(body["metadata"].take()))
    }
}

/// The one-level namespaces of a list answer (`[["a"], ["b"]]`).
fn namespace_names(body: &serde_json::Value) -> Vec<String> {
    body["namespaces"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter_map(|n| match n.as_array().map(Vec::as_slice) {
                    Some([one]) => one.as_str().map(str::to_string),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The current schema's fields: a primitive's type as Iceberg writes it,
/// a nested one's kind (`struct`, `list`, `map`).
fn current_columns(metadata: &serde_json::Value) -> Option<Vec<(String, String)>> {
    let id = metadata["current-schema-id"].as_i64()?;
    let schema = metadata["schemas"]
        .as_array()?
        .iter()
        .find(|s| s["schema-id"].as_i64() == Some(id))?;
    schema["fields"]
        .as_array()?
        .iter()
        .map(|f| {
            let name = f["name"].as_str()?.to_string();
            let ty = f["type"]
                .as_str()
                .or_else(|| f["type"]["type"].as_str())?
                .to_string();
            Some((name, ty))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_level_namespaces_are_listed_and_nested_ones_left_out() {
        let body = json!({ "namespaces": [["loans_bronze"], ["a", "b"], ["loans_silver"]] });
        assert_eq!(namespace_names(&body), ["loans_bronze", "loans_silver"]);
        assert!(namespace_names(&json!({})).is_empty());
    }

    #[test]
    fn a_tables_columns_come_from_its_current_schema() {
        let metadata = json!({
            "current-schema-id": 1,
            "schemas": [
                { "schema-id": 0, "fields": [{ "id": 1, "name": "old", "type": "int" }] },
                { "schema-id": 1, "fields": [
                    { "id": 1, "name": "Id", "type": "string" },
                    { "id": 2, "name": "amount", "type": "decimal(14,2)" },
                    { "id": 3, "name": "tags", "type": { "type": "list", "element": "string" } }
                ] }
            ]
        });
        assert_eq!(
            current_columns(&metadata).unwrap(),
            [
                ("Id".to_string(), "string".to_string()),
                ("amount".into(), "decimal(14,2)".into()),
                ("tags".into(), "list".into())
            ]
        );
        assert!(current_columns(&json!({ "schemas": [] })).is_none());
    }
}

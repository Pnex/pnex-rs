use super::*;

fn doc(paths: Value) -> Value {
    json!({
        "openapi": "3.0.0",
        "info": {"title": "Forge"},
        "servers": [{"url": "https://{host}/api/v1", "variables": {"host": {"default": "forge.example.org"}}}],
        "components": {
            "securitySchemes": {
                "consent": {"type": "oauth2", "flows": {"authorizationCode": {}}},
                "token": {"type": "apiKey", "in": "header", "name": "X-Token"}
            },
            "schemas": {
                "Base": {"type": "object", "properties": {"id": {"type": "integer"}}},
                "Page": {"allOf": [{"$ref": "#/components/schemas/Base"}, {"properties": {
                    "items": {"type": "array", "items": {}},
                    "nextPageToken": {"type": "string"}
                }}]}
            }
        },
        "paths": paths
    })
}

fn one(paths: Value) -> Converted {
    let out = import(&doc(paths), "forge").unwrap();
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    out.requests.into_iter().next().unwrap()
}

fn refused(paths: Value) -> String {
    let out = import(&doc(paths), "forge").unwrap();
    assert!(out.requests.is_empty());
    out.refused[0].reason.clone()
}

fn q(name: &str, schema: Value) -> Value {
    json!({"name": name, "in": "query", "schema": schema})
}

fn list() -> Value {
    json!({"200": {"content": {"application/json": {"schema": {"type": "array", "items": {}}}}}})
}

#[test]
fn the_connector_takes_the_host_and_the_way_to_sign_in() {
    let out = import(&doc(json!({})), "forge").unwrap();
    let rest = out.connector.rest.unwrap();
    assert_eq!(out.connector.host, "forge.example.org");
    assert_eq!((out.connector.port, out.connector.tls), (443, true));
    assert_eq!(rest.base_path, "/api/v1");
    assert_eq!(
        (rest.auth, rest.header_name.as_str()),
        (RestAuth::Header, "X-Token")
    );
    assert_eq!(out.auth_missing, None);

    let old = json!({
        "swagger": "2.0", "host": "a.example.org", "basePath": "/v2", "paths": {},
        "securityDefinitions": {"key": {"type": "apiKey", "in": "query", "name": "key"}}
    });
    let out = import(&old, "a").unwrap();
    assert_eq!(out.connector.host, "a.example.org");
    assert_eq!(out.auth_missing.as_deref(), Some("key_in_url"));
    assert!(import(&json!({"paths": {}}), "x").is_none());

    // What the selection adds to a scheme (D1568): the word before a key, a fixed user.
    let mut prefixed = doc(json!({}));
    prefixed["components"]["securitySchemes"]["token"]["x-pnex-prefix"] = json!("Token ");
    let out = import(&prefixed, "forge").unwrap();
    assert_eq!(out.connector.rest.unwrap().header_prefix, "Token ");
    let mut user = doc(json!({}));
    user["components"]["securitySchemes"] =
        json!({"key": {"type": "http", "scheme": "basic", "x-pnex-username": "apikey"}});
    let out = import(&user, "forge").unwrap();
    assert_eq!(out.connector.username, "apikey");
}

#[test]
fn a_list_gets_typed_parameters_and_its_paging() {
    let c = one(json!({"/repos/{repoId}/issues": {
        "parameters": [{"name": "repoId", "in": "path", "required": true, "schema": {"type": "string"}}],
        "get": {
            "operationId": "listRepoIssues", "summary": "List issues", "tags": ["Issues/Open"],
            "parameters": [
                q("state", json!({"type": "string", "enum": ["open", "closed"]})),
                q("since", json!({"type": "string", "format": "date-time"})),
                q("page", json!({"type": "integer"})),
                q("per_page", json!({"type": "integer", "maximum": 30}))
            ],
            "responses": list()
        }
    }}));
    let q = &c.query;
    assert_eq!(
        (q.key.as_str(), q.name.as_str()),
        ("list_repo_issues", "List issues")
    );
    assert_eq!(q.folder, "Forge/Issues Open");
    let r = q.request.as_ref().unwrap();
    assert_eq!(r.path, "/repos/{{repo_id}}/issues");
    assert_eq!(r.query["state"], "{{state}}");
    assert!(!r.query.contains_key("page") && !r.query.contains_key("per_page"));
    let kinds: Vec<_> = q
        .params
        .iter()
        .map(|p| (p.name.as_str(), p.kind, p.optional))
        .collect();
    assert_eq!(
        kinds,
        [
            ("repo_id", ParamKind::Text, false),
            ("state", ParamKind::Choice, true),
            ("since", ParamKind::Timestamp, true),
            ("size", ParamKind::Integer, false),
            ("pages", ParamKind::Integer, false),
        ]
    );
    assert_eq!(
        q.params[3].default,
        Some(json!(30)),
        "never past the maximum"
    );
    let p = q.paging.as_ref().unwrap();
    assert_eq!((p.paging, p.page_param.as_str()), (Paging::Page, "page"));
    assert!(!c.first_page_only);
    // The request plays: page two asks for what the service documents.
    let given = json!({"repo_id": "a/b", "state": "open"});
    let call = q.call(given.as_object().unwrap(), None).unwrap();
    assert_eq!(call.read.path, "/repos/a%2Fb/issues");
    let sent = call.read.page_params(1, None);
    for pair in [("page", "2"), ("per_page", "30"), ("state", "open")] {
        assert!(sent.contains(&(pair.0.into(), pair.1.into())), "{sent:?}");
    }
}

#[test]
fn a_cursor_and_its_rows_are_found_through_references() {
    let answer = json!({"200": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Page"}}}}});
    let c = one(json!({"/things": {"get": {
        "parameters": [q("pageToken", json!({"type": "string"}))], "responses": answer
    }}}));
    let p = c.query.paging.as_ref().unwrap();
    assert_eq!(
        (p.paging, p.cursor_param.as_str()),
        (Paging::Cursor, "pageToken")
    );
    assert_eq!(p.cursor_pointer, "/nextPageToken");
    assert_eq!(c.query.records, "/items");
    assert_eq!(c.query.key, "get_things");
}

/// Gotify: `since` asks for the rows before an id, and the answer gives the next one.
#[test]
fn a_since_echoed_by_the_answer_is_a_cursor() {
    let page = json!({"type": "object", "properties": {
        "paging": {"type": "object", "properties": {"since": {"type": "integer"}}},
        "messages": {"type": "array", "items": {}}
    }});
    let c = one(json!({"/message": {"get": {
        "parameters": [q("since", json!({"type": "integer"})), q("limit", json!({"type": "integer"}))],
        "responses": {"200": {"content": {"application/json": {"schema": page}}}}
    }}}));
    let p = c.query.paging.as_ref().unwrap();
    assert_eq!(
        (p.paging, p.cursor_param.as_str(), p.cursor_pointer.as_str()),
        (Paging::Cursor, "since", "/paging/since")
    );
}

#[test]
fn a_post_is_a_read_only_when_the_selection_says_so() {
    let body = json!({"content": {"application/json": {"schema": {"type": "object"}}}});
    let op = |read: Value| {
        json!({"/points/scroll": {"post": {
            "requestBody": body, "responses": list(), "x-pnex-read": read
        }}})
    };
    let paging = json!({"paging": "cursor", "cursor_pointer": "/result/next_page_offset",
                        "cursor_param": "offset", "size_param": "limit", "page_size": 10});
    let c = one(op(json!({"records": "/result/points", "paging": paging})));
    assert_eq!(c.query.mode, QueryMode::Read);
    assert_eq!(c.query.records, "/result/points");
    assert!(
        c.query.violations().is_empty(),
        "{:?}",
        c.query.violations()
    );
    let p = c.query.paging.as_ref().unwrap();
    assert_eq!(
        (p.paging, p.cursor_param.as_str()),
        (Paging::Cursor, "offset")
    );
    // Without the declaration, a POST stays a write.
    assert_eq!(one(op(Value::Null)).query.mode, QueryMode::Write);
}

#[test]
fn the_selection_gives_a_get_the_paging_its_spec_leaves_out() {
    let read = json!({"records": "/data", "paging": {
        "paging": "offset", "page_param": "offset", "size_param": "limit", "page_size": 10}});
    let c = one(json!({"/api/user": {"get": {
        "responses": {"2XX": {"description": "ok"}}, "x-pnex-read": read
    }}}));
    assert_eq!(
        (c.query.mode, c.query.records.as_str()),
        (QueryMode::Read, "/data")
    );
    let p = c.query.paging.as_ref().unwrap();
    assert_eq!(
        (p.paging, p.page_param.as_str()),
        (Paging::Offset, "offset")
    );
    assert!(
        c.query.violations().is_empty(),
        "{:?}",
        c.query.violations()
    );
}

#[test]
fn a_required_value_with_a_default_may_be_left_out() {
    let c = one(json!({"/docs": {"get": {
        "parameters": [{"name": "csvDelimiter", "in": "query", "required": true,
                        "schema": {"type": "string", "default": ","}}],
        "responses": list()
    }}}));
    let p = c
        .query
        .params
        .iter()
        .find(|p| p.name == "csv_delimiter")
        .unwrap();
    assert_eq!((p.optional, &p.default), (true, &None));
}

#[test]
fn pages_counted_from_zero_start_at_zero() {
    let c = one(json!({"/things": {"get": {
        "parameters": [q("page", json!({"type": "integer", "default": 0}))], "responses": list()
    }}}));
    let p = c.query.paging.as_ref().unwrap();
    assert_eq!((p.paging, p.first_page), (Paging::Page, Some(0)));
    assert!(!c.first_page_only);
    let call = c.query.call(&Default::default(), None).unwrap();
    let first = call.read.page_params(0, None);
    assert!(first.contains(&("page".into(), "0".into())), "{first:?}");
}

#[test]
fn a_single_object_with_a_list_is_one_row() {
    let schema =
        json!({"properties": {"id": {}, "title": {}, "labels": {"type": "array", "items": {}}}});
    let answer = json!({"200": {"content": {"application/json": {"schema": schema}}}});
    let c = one(json!({"/issues/{id}": {"get": {"responses": answer}}}));
    assert_eq!(c.query.records, "");
    assert!(c.query.paging.is_none());
}

#[test]
fn a_body_never_sends_null_for_what_was_not_given() {
    let body = |required: Value| {
        json!({"content": {"application/json": {"schema": {
        "required": required,
        "properties": {"title": {"type": "string"}, "labels": {"type": "array", "items": {}}}
    }}}, "required": true})
    };
    let c = one(json!({"/a": {"post": {"requestBody": body(json!(["title", "labels"]))}}}));
    let r = c.query.request.unwrap();
    assert_eq!(
        r.body,
        Some(json!({"title": "{{title}}", "labels": "{{labels}}"}))
    );
    assert_eq!(c.query.mode, QueryMode::Write);

    let c = one(json!({"/a": {"post": {"requestBody": body(json!(["title"]))}}}));
    assert_eq!(
        c.query.request.as_ref().unwrap().body,
        Some(json!("{{body}}"))
    );
    assert_eq!(
        c.query.params[0].description,
        "JSON body. Required: title. Optional: labels."
    );
    let given = json!({"body": {"title": "T"}});
    let call = c.query.call(given.as_object().unwrap(), None).unwrap();
    assert_eq!(call.body, Some(json!({"title": "T"})));
}

#[test]
fn a_fixed_header_goes_on_the_connector() {
    let mut d = doc(json!({"/users": {"get": {"parameters": [
        {"name": "OCS-APIRequest", "in": "header", "required": true, "schema": {"type": "string"}}]}}}));
    // Without the header of the selection, the required header refuses the operation.
    assert!(import(&d, "forge").unwrap().requests.is_empty());
    d["x-pnex-headers"] = json!({"OCS-APIRequest": "true"});
    let out = import(&d, "forge").unwrap();
    assert_eq!(out.requests.len(), 1, "{:?}", out.refused);
    let headers = out.connector.rest.unwrap().headers;
    assert_eq!(
        headers.get("OCS-APIRequest").map(String::as_str),
        Some("true")
    );
}

#[test]
fn a_form_body_sends_its_fields() {
    let schema = json!({"type": "object", "required": ["type"], "properties": {
        "type": {"type": "string"}, "to": {"type": "array", "items": {}},
        "content": {"type": "string"}}});
    let form = json!({"content": {"application/x-www-form-urlencoded": {"schema": schema}}});
    let c = one(json!({"/messages": {"post": {"requestBody": form}}}));
    let r = c.query.request.as_ref().unwrap();
    assert_eq!((r.body.as_ref(), r.form.len()), (None, 3));
    assert!(
        c.query.violations().is_empty(),
        "{:?}",
        c.query.violations()
    );
    // An optional field left out is not sent; a list goes as its JSON text.
    let given = json!({"type": "stream", "to": [7]});
    let call = c.query.call(given.as_object().unwrap(), None).unwrap();
    let mut sent = call.form.clone();
    sent.sort();
    assert_eq!(
        sent,
        [
            ("to".into(), "[7]".into()),
            ("type".into(), "stream".into())
        ]
    );

    // Never with a JSON body, never on a read.
    let mut both = c.query.clone();
    both.request.as_mut().unwrap().body = Some(json!({}));
    assert!(both
        .violations()
        .contains(&"request.form not_allowed".into()));
    let file = json!({"content": {"application/x-www-form-urlencoded": {"schema": {
        "properties": {"f": {"type": "string", "format": "binary"}}}}}});
    assert_eq!(
        refused(json!({"/f": {"post": {"requestBody": file}}})),
        "body:file"
    );
}

#[test]
fn what_cannot_be_written_says_why() {
    let form = json!({"required": true, "content": {"application/x-www-form-urlencoded": {}}});
    assert_eq!(
        refused(json!({"/a": {"post": {"requestBody": form}}})),
        "body:form"
    );
    let pdf = json!({"200": {"content": {"application/pdf": {}}}});
    assert_eq!(
        refused(json!({"/a": {"get": {"responses": pdf}}})),
        "answer:not_json"
    );
    assert_eq!(refused(json!({"/a/{+name}": {"get": {}}})), "path");
    let tenant =
        json!([{"name": "Tenant", "in": "header", "required": true, "schema": {"type": "string"}}]);
    assert_eq!(
        refused(json!({"/a": {"get": {"parameters": tenant}}})),
        "header:Tenant"
    );
    // A header with one value is written in the request.
    let version = json!([{"name": "Api-Version", "in": "header", "required": true, "schema": {"enum": ["2026-01"]}}]);
    let c = one(json!({"/a": {"get": {"parameters": version}}}));
    assert_eq!(c.query.request.unwrap().headers["Api-Version"], "2026-01");
}

#[test]
fn too_many_parameters_are_listed_not_lost() {
    let many: Vec<Value> = (0..20)
        .map(|i| q(&format!("f{i}"), json!({"type": "string"})))
        .collect();
    let c = one(json!({"/a": {"get": {"parameters": many, "responses": list()}}}));
    assert_eq!(c.query.params.len(), PARAMS_MAX);
    assert_eq!(c.left_out.len(), 8);
}

#[test]
fn a_hostile_document_ends() {
    let looped = json!({"200": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Loop"}}}}});
    let mut d = doc(json!({"/a": {"get": {"responses": looped}}}));
    d["components"]["schemas"]["Loop"] = json!({"allOf": [{"$ref": "#/components/schemas/Loop"}]});
    assert_eq!(import(&d, "x").unwrap().requests.len(), 1);
    d["components"]["schemas"]["Loop"] = json!({"$ref": "#/components/schemas/Loop"});
    assert_eq!(import(&d, "x").unwrap().requests.len(), 1);
    // Two branches at each level would double the work each time.
    let twice = json!({"$ref": "#/components/schemas/Loop"});
    d["components"]["schemas"]["Loop"] = json!({"allOf": vec![twice; 30]});
    assert_eq!(import(&d, "x").unwrap().requests.len(), 1);
    assert!(import(
        &json!({"openapi": "3.0.0", "paths": {"/a": {"get": 1, "post": null}}}),
        "x"
    )
    .is_some());
}

#[test]
fn pages_of_other_names() {
    let ask = |name: &str, schema: Value, size: &str| {
        let ps = json!([q(name, schema), q(size, json!({"type": "integer"}))]);
        one(json!({"/a": {"get": {"parameters": ps, "responses": list()}}}))
            .query
            .paging
            .map(|p| p.paging)
    };
    // Counted from 1 only when the document says so.
    let one_up = json!({"type": "integer", "minimum": 1});
    assert_eq!(ask("p", one_up.clone(), "ps"), Some(Paging::Page));
    assert_eq!(ask("pageIndex", one_up, "pageSize"), Some(Paging::Page));
    assert_eq!(
        ask("pageIndex", json!({"type": "integer"}), "pageSize"),
        None
    );
    assert_eq!(
        ask("first", json!({"type": "integer"}), "max"),
        Some(Paging::Offset)
    );
    // An offset from 1 numbers pages, as OpenProject's does.
    let from_one = json!({"type": "integer", "default": 1});
    assert_eq!(ask("offset", from_one, "pageSize"), Some(Paging::Page));
}

#[test]
fn a_search_gives_what_the_path_names_before_it() {
    let arrays = json!({"type": "object", "properties": {
        "issues": {"type": "array"}, "rules": {"type": "array"}
    }});
    let found = json!({"200": {"content": {"application/json": {"schema": arrays}}}});
    let c = one(json!({"/issues/search": {"get": {"responses": found}}}));
    assert_eq!(c.query.records, "/issues");
}

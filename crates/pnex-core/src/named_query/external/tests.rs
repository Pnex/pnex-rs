use super::*;
use serde_json::json;

fn query(v: Value) -> NamedQuery {
    serde_json::from_value(v).unwrap()
}

fn given(v: Value) -> Given {
    v.as_object().unwrap().clone()
}

/// The shape a pack ships (connectors.md §6.5).
fn pipelines() -> NamedQuery {
    query(json!({
        "key": "v4_pipelines", "name": "List pipelines", "folder": "GitLab/v4/CI",
        "connector": "gitlab", "kind": "http",
        "params": [
            {"name": "project", "type": "text"},
            {"name": "status", "type": "text", "optional": true},
            {"name": "size", "type": "integer", "default": 50},
            {"name": "pages", "type": "integer", "default": 5}
        ],
        "request": {
            "path": "/v4/projects/{{project}}/pipelines",
            "query": {"status": "{{status}}", "order": "id"}
        },
        "paging": {"paging": "link", "size_param": "per_page",
                   "page_size": "{{size}}", "max_pages": "{{pages}}"}
    }))
}

fn sql() -> NamedQuery {
    query(json!({
        "key": "orders", "name": "Orders", "connector": "erp",
        "params": [
            {"name": "customer", "type": "text"},
            {"name": "since", "type": "date", "optional": true}
        ],
        "sql": "SELECT id FROM orders WHERE ({{since}} IS NULL OR day >= {{since}}) AND c = {{customer}}"
    }))
}

fn body(body: Value) -> NamedQuery {
    query(json!({
        "key": "create", "name": "Create", "connector": "helpdesk", "kind": "http", "mode": "write",
        "params": [
            {"name": "title", "type": "text"},
            {"name": "count", "type": "integer", "optional": true}
        ],
        "request": {"method": "post", "path": "/tickets", "body": body}
    }))
}

#[test]
fn a_page_size_is_a_parameter_with_a_default() {
    let q = pipelines();
    assert!(q.violations().is_empty(), "{:?}", q.violations());
    let call = q.call(&given(json!({"project": "a/b c"})), None).unwrap();
    assert_eq!(call.read.path, "/v4/projects/a%2Fb%20c/pipelines");
    assert_eq!(call.read.max_pages, Some(5));
    let page = call.read.page_params(0, None);
    assert!(page.contains(&("per_page".into(), "50".into())), "{page:?}");
    assert!(!page.iter().any(|(k, _)| k == "status"), "{page:?}");
    let call = q
        .call(
            &given(json!({"project": "1", "size": 10, "pages": 2})),
            None,
        )
        .unwrap();
    assert_eq!(
        (call.read.page_size, call.read.max_pages),
        (Some(10), Some(2))
    );
    for (name, v) in [
        ("size", json!(0)),
        ("pages", json!(-1)),
        ("size", json!("x")),
    ] {
        let mut g = given(json!({"project": "1"}));
        g.insert(name.into(), v);
        assert_eq!(
            q.call(&g, None).unwrap_err(),
            (name.into(), "invalid".into())
        );
    }
}

#[test]
fn a_url_parameter_takes_a_variable() {
    let mut q = pipelines();
    let query = &mut q.request.as_mut().unwrap().query;
    query.insert("filter".into(), "status:{{status}}".into());
    query.insert("limit".into(), "{{size}}".into());
    assert!(q.violations().is_empty(), "{:?}", q.violations());
    let sent = |g| q.call(&given(g), None).unwrap().read.params;
    // Left out with its parameter, alone or inside a longer text.
    let none = sent(json!({"project": "1"}));
    assert_eq!(
        none,
        [("limit", "50"), ("order", "id")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into()
    );
    // One value, encoded by the client: never a second URL parameter.
    let some = sent(json!({"project": "1", "status": "a&admin=1", "size": 7}));
    assert_eq!(some["status"], "a&admin=1");
    assert_eq!(some["filter"], "status:a&admin=1");
    assert_eq!(some["limit"], "7");
    let mut unknown = q.clone();
    let query = &mut unknown.request.as_mut().unwrap().query;
    query.insert("x".into(), "{{nope}}".into());
    assert!(unknown
        .violations()
        .contains(&"request.query unknown_param:nope".into()));
}

#[test]
fn a_value_never_leaves_its_path_segment() {
    let q = pipelines();
    for p in ["..", ".", ""] {
        assert!(
            q.call(&given(json!({ "project": p })), None).is_err(),
            "{p}"
        );
    }
    // Encoded: still one segment, on the same host.
    let call = q
        .call(
            &given(json!({"project": "../../x?y=1#@evil.example/%2e"})),
            None,
        )
        .unwrap();
    assert_eq!(
        call.read.path,
        "/v4/projects/..%2F..%2Fx%3Fy%3D1%23%40evil.example%2F%252e/pipelines"
    );
    for path in [
        "https://evil.example/x",
        "v4/x",
        "/v4/../x",
        "/v4/%2E%2e/x",
        "/x?y={{project}}",
    ] {
        let mut q = pipelines();
        q.request.as_mut().unwrap().path = path.into();
        assert!(
            q.violations().contains(&"request.path invalid".into()),
            "{path}"
        );
    }
}

#[test]
fn the_connector_gives_its_paging_unless_the_query_has_one() {
    let default: QueryPaging =
        serde_json::from_value(json!({"paging": "page", "page_param": "page", "page_size": 20}))
            .unwrap();
    assert!(default.check().is_none());
    let mut q = pipelines();
    let g = given(json!({"project": "1"}));
    assert_eq!(
        q.call(&g, Some(&default)).unwrap().read.paging,
        Paging::Link
    );
    q.paging = None;
    assert_eq!(q.call(&g, Some(&default)).unwrap().read.page_size, Some(20));
    let write = body(json!({"title": "{{title}}"}));
    let g = given(json!({"title": "t"}));
    assert_eq!(
        write.call(&g, Some(&default)).unwrap().read.paging,
        Paging::None
    );
    let templated = QueryPaging {
        page_size: Some(json!("{{size}}")),
        ..default
    };
    assert!(templated.check().is_some(), "a connector has no parameter");
}

#[test]
fn sql_values_are_bound_never_written() {
    let q = sql();
    assert!(q.violations().is_empty(), "{:?}", q.violations());
    let g = given(json!({"customer": "x'; DROP TABLE orders; --"}));
    let pg = q.bound(&g, Dialect::Postgres).unwrap();
    assert_eq!(
        pg.text,
        "SELECT id FROM orders WHERE ($1 IS NULL OR day >= $1) AND c = $2"
    );
    assert_eq!(
        pg.values,
        vec![
            (ParamKind::Date, None),
            (ParamKind::Text, Some("x'; DROP TABLE orders; --".into()))
        ]
    );
    let my = q.bound(&g, Dialect::Mysql).unwrap();
    assert_eq!(my.text.matches('?').count(), 3);
    assert_eq!(my.values.len(), 3);
    let ms = q.bound(&g, Dialect::SqlServer).unwrap();
    assert_eq!(ms.text, pg.text.replace('$', "@P"));
    let ch = q.bound(&g, Dialect::Clickhouse).unwrap();
    assert_eq!(
        ch.text,
        "SELECT id FROM orders WHERE ({p1:Nullable(Date32)} IS NULL OR day >= {p1:Nullable(Date32)}) AND c = {p2:String}"
    );
}

#[test]
fn a_body_takes_typed_values_and_refuses_a_token_in_a_string() {
    let q = body(json!({"title": "{{title}}", "n": ["{{count}}", 1]}));
    assert!(q.violations().is_empty(), "{:?}", q.violations());
    let sent = |g| q.call(&given(g), None).unwrap().body.unwrap();
    assert_eq!(
        sent(json!({"title": "a\", \"admin\": true", "count": "3"})),
        json!({"title": "a\", \"admin\": true", "n": [3, 1]})
    );
    assert_eq!(
        sent(json!({"title": "t"})),
        json!({"title": "t", "n": [null, 1]})
    );
    let v = body(json!({"title": "Bug: {{title}}"})).violations();
    assert!(v.contains(&"params token_in_string".into()), "{v:?}");
}

#[test]
fn a_post_declared_a_read_pages_with_its_body() {
    // A search that changes nothing (D1286), paged by a cursor in its body.
    let mut q = query(json!({
        "key": "scroll", "name": "Scroll points", "connector": "qdrant", "kind": "http",
        "params": [{"name": "size", "type": "integer", "default": 10}],
        "request": {"method": "post", "path": "/collections/c/points/scroll",
                    "body": {"with_payload": true}},
        "records": "/result/points",
        "paging": {"paging": "cursor", "cursor_pointer": "/result/next_page_offset",
                   "cursor_param": "offset", "size_param": "limit", "page_size": "{{size}}"}
    }));
    assert!(q.violations().is_empty(), "{:?}", q.violations());
    let call = q.call(&given(json!({})), None).unwrap();
    assert_eq!(call.body, Some(json!({"with_payload": true})));
    q.request.as_mut().unwrap().body = Some(json!([1]));
    let refused = q.call(&given(json!({})), None).unwrap_err();
    assert_eq!(refused, ("body".to_string(), "not_object".to_string()));
    q.request.as_mut().unwrap().method = HttpMethod::Put;
    assert!(q.violations().contains(&"mode mismatch".into()));
}

#[test]
fn the_mode_says_what_the_call_does() {
    let mut q = pipelines();
    q.mode = QueryMode::Write;
    let v = q.violations();
    assert!(v.contains(&"mode mismatch".into()), "{v:?}");
    assert!(
        v.contains(&"paging mismatch".into()),
        "a paged write repeats it: {v:?}"
    );
    let mut q = sql();
    q.paging = Some(QueryPaging::default());
    assert!(q.violations().contains(&"paging mismatch".into()));
    for (doc, want) in [
        ("{ me { id } }", Some(QueryMode::Read)),
        (
            "query($r: [String!] = [\"mutation {\"]) { a(r: $r) { b } }",
            Some(QueryMode::Read),
        ),
        ("# query\nmutation M { a }", Some(QueryMode::Write)),
        (
            "fragment F on T { x } mutation { a { ...F } }",
            Some(QueryMode::Write),
        ),
        ("query mutation { a }", Some(QueryMode::Read)),
        ("query A { a } mutation B { b }", None),
        ("subscription { a }", None),
        ("query { a ", None),
        (
            "query { a(x: \"\"\"} mutation {\"\"\") }",
            Some(QueryMode::Read),
        ),
        ("", None),
    ] {
        assert_eq!(operation(doc), want, "{doc}");
    }
}

#[test]
fn a_sql_write_is_a_data_statement() {
    for (sql, ok) in [
        ("INSERT INTO t VALUES (1)", true),
        ("  update t SET a = 1", true),
        ("DROP TABLE t", false),
        ("COMMIT", false),
        ("CALL p()", false),
    ] {
        let q = query(
            json!({"key": "w", "name": "W", "connector": "erp", "mode": "write", "sql": sql}),
        );
        assert_eq!(q.violations().is_empty(), ok, "{sql}");
    }
}

#[test]
fn graphql_pages_by_cursor_through_a_variable() {
    let q = query(json!({
        "key": "issues", "name": "Issues", "connector": "forge", "kind": "graphql",
        "params": [{"name": "repo", "type": "text"}],
        "graphql": {
            "query": "query($repo: String!, $after: String) { r(name: $repo) { issues(after: $after) { nodes { title } } } }",
            "variables": {"repo": "{{repo}}"}
        },
        "records": "/data/r/issues/nodes",
        "paging": {"paging": "cursor", "cursor_param": "after",
                   "cursor_pointer": "/data/r/issues/pageInfo/endCursor", "max_pages": 3}
    }));
    assert!(q.violations().is_empty(), "{:?}", q.violations());
    let call = q.call(&given(json!({"repo": "x"})), None).unwrap();
    assert_eq!(call.method, HttpMethod::Post);
    assert_eq!(call.body.unwrap()["variables"], json!({"repo": "x"}));
    assert_eq!(call.read.max_pages, Some(3));
    let mut paged = q.clone();
    paged.paging.as_mut().unwrap().paging = Paging::Link;
    assert!(paged.violations().contains(&"paging invalid".into()));
}

#[test]
fn a_query_holds_only_what_its_kind_uses() {
    let mut q = pipelines();
    q.sql = "SELECT 1".into();
    assert!(q.violations().contains(&"sql not_allowed".into()));
    q.request = None;
    assert!(q.violations().contains(&"request required".into()));
    let mut q = pipelines();
    q.connector.clear();
    assert!(q.violations().contains(&"connector required".into()));
    let mut q = pipelines();
    q.params[2].optional = true;
    assert!(q.violations().contains(&"params.size default".into()));
    let mut q = pipelines();
    q.params[2].kind = ParamKind::Text;
    q.params[2].default = None;
    assert!(q
        .violations()
        .contains(&"paging.page_size not_integer".into()));
    let mut q = pipelines();
    let headers = &mut q.request.as_mut().unwrap().headers;
    headers.insert("X-Project".into(), "{{project}}".into());
    assert!(q.violations().contains(&"request.headers invalid".into()));
    for (folder, ok) in [
        ("", true),
        ("a/b/c/d/e", true),
        ("a/b/c/d/e/f", false),
        ("a//b", false),
        ("/a", false),
        (" a", false),
    ] {
        let mut q = pipelines();
        q.folder = folder.into();
        assert_eq!(q.violations().is_empty(), ok, "{folder:?}");
    }
    let mut q = pipelines();
    let headers = &mut q.request.as_mut().unwrap().headers;
    headers.insert("Authorization".into(), "Bearer x".into());
    assert!(q.violations().contains(&"request.headers invalid".into()));
}

/// `flatten` goes through serde's buffer: numbers must survive it.
#[test]
fn a_view_survives_the_wire() {
    let view = super::super::NamedQueryView {
        pack: "gitlab".into(),
        query: pipelines(),
    };
    let text = serde_json::to_string(&view).unwrap();
    let back: super::super::NamedQueryView = serde_json::from_str(&text).unwrap();
    assert_eq!(back.query, view.query);
}

#[test]
fn a_pack_connector_has_no_place_for_a_secret() {
    use crate::connectors::{ConnectorInput, PackConnector};
    let ok = json!({"name": "gitlab", "kind": "rest", "host": "gitlab.com", "port": 443,
        "rest": {"base_path": "/api", "auth": "header", "header_name": "PRIVATE-TOKEN",
                 "paging": {"paging": "link", "size_param": "per_page", "page_size": 50}}});
    let c: PackConnector = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(ConnectorInput::from(c).violation(), None);
    let mut secret = ok.clone();
    secret["password"] = json!({"value": "s3cret"});
    assert!(serde_json::from_value::<PackConnector>(secret).is_err());
    let mut paged = ok;
    paged["rest"]["paging"]["page_size"] = json!("{{size}}");
    let c: PackConnector = serde_json::from_value(paged).unwrap();
    assert_eq!(
        ConnectorInput::from(c).violation(),
        Some(("rest.paging", "invalid".into()))
    );
}

#[test]
fn a_value_written_in_a_statement_stays_a_value() {
    let q = query(json!({
        "name": "n", "connector": "erp", "kind": "sql", "mode": "read",
        "params": [{"name": "who", "type": "text"}, {"name": "n", "type": "integer"},
                   {"name": "since", "type": "date", "optional": true},
                   {"name": "cursor", "type": "text", "default": "0"}],
        "sql": "SELECT 1 WHERE a = {{who}} AND b = {{n}} AND c > {{since}} AND d > {{cursor}}"
    }));
    let who = given(json!({"who": "x\\' OR 1=1 --", "n": -3}));
    assert_eq!(
        q.written(&who, Dialect::Postgres, true).unwrap(),
        "SELECT 1 WHERE a = E'x\\\\'' OR 1=1 --' AND b = (-3) AND c > NULL AND d > {{cursor}}"
    );
    let my = q.written(&who, Dialect::Mysql, false).unwrap();
    assert!(my.contains("a = CONVERT(x'785c27204f"), "{my}");
    assert!(my.ends_with("d > CONVERT(x'30' USING utf8mb4)"), "{my}");
    // UTF-16, low byte first: what `nvarchar` holds.
    let ms = q.written(&who, Dialect::SqlServer, false).unwrap();
    assert!(ms.contains("a = CAST(0x78005c0027002000"), "{ms}");
    assert!(ms.ends_with("d > CAST(0x3000 AS nvarchar(max))"), "{ms}");
    let ch = q.written(&who, Dialect::Clickhouse, false).unwrap();
    assert!(ch.contains(r"a = '\x78\x5c\x27\x20"), "{ch}");
    assert!(ch.ends_with(r"d > '\x30'"), "{ch}");
    let trino = q.written(&who, Dialect::Trino, false).unwrap();
    assert!(trino.contains("a = from_utf8(X'785c27204f"), "{trino}");
    assert!(trino.contains("b = (-3) AND c > NULL"), "{trino}");
    assert_eq!(literal(ParamKind::Integer, "5", Dialect::Trino), "5");
    assert!(q
        .written(
            &given(json!({"who": "a", "n": "1; DROP"})),
            Dialect::Postgres,
            true
        )
        .is_err());
}

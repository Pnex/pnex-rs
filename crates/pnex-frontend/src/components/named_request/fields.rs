//! The fields of a request (connectors.md D1160–D1168): what leaves, its parameters and
//! how a long read goes on. The caller holds the definition; this only edits it.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::connectors::mongo::MongoQuery;
use pnex_core::connectors::rest::Paging;
use pnex_core::connectors::search::SearchQuery;
use pnex_core::connectors::ConnectorKind;
use pnex_core::named_query::{
    GraphqlRequest, HttpMethod, HttpRequest, NamedParam, NamedQuery, ParamKind, QueryKind,
    QueryMode, QueryPaging,
};
use serde_json::Value;

use super::{kind_label, raw};
use crate::components::icons;
use crate::components::ui::{
    BTN_GHOST, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT,
};

const METHODS: [(HttpMethod, &str); 5] = [
    (HttpMethod::Get, "GET"),
    (HttpMethod::Post, "POST"),
    (HttpMethod::Put, "PUT"),
    (HttpMethod::Patch, "PATCH"),
    (HttpMethod::Delete, "DELETE"),
];

const PARAM_KINDS: [ParamKind; 9] = [
    ParamKind::Text,
    ParamKind::Integer,
    ParamKind::Number,
    ParamKind::Date,
    ParamKind::Timestamp,
    ParamKind::Uuid,
    ParamKind::Choice,
    ParamKind::Json,
    ParamKind::Table,
];

const PAGINGS: [Paging; 5] = [
    Paging::None,
    Paging::Page,
    Paging::Offset,
    Paging::Cursor,
    Paging::Link,
];

fn paging_label(p: Paging) -> String {
    match p {
        Paging::None => t!("nr-paging-none"),
        Paging::Page => t!("nr-paging-page"),
        Paging::Offset => t!("nr-paging-offset"),
        Paging::Cursor => t!("nr-paging-cursor"),
        Paging::Link => t!("nr-paging-link"),
    }
    .to_string()
}

type Edit = Callback<Box<dyn FnOnce(&mut NamedQuery)>>;

fn http(q: &mut NamedQuery) -> &mut HttpRequest {
    q.request.get_or_insert_default()
}

fn graphql(q: &mut NamedQuery) -> &mut GraphqlRequest {
    q.graphql.get_or_insert_default()
}

/// The Tables of the org, read only (D1240).
pub fn set_tables(q: &mut NamedQuery) {
    q.connector = String::new();
    set_kind(q, QueryKind::Sql);
    q.mode = QueryMode::Read;
}

/// Another kind of request: what only the old one had goes.
pub fn set_kind(q: &mut NamedQuery, kind: QueryKind) {
    let written = q.request.is_some()
        || q.graphql.is_some()
        || q.mongodb.is_some()
        || q.elasticsearch.is_some();
    if q.kind == kind && (kind == QueryKind::Sql || written) {
        return;
    }
    q.kind = kind;
    q.mode = QueryMode::Read;
    q.sql = String::new();
    q.records = String::new();
    q.paging = None;
    q.request = (kind == QueryKind::Http).then(HttpRequest::default);
    q.graphql = (kind == QueryKind::Graphql).then(GraphqlRequest::default);
    q.mongodb = (kind == QueryKind::Mongodb).then(MongoQuery::default);
    q.elasticsearch = (kind == QueryKind::Elasticsearch).then(SearchQuery::default);
}

/// The kinds of request a connector understands; the first one is its default.
pub fn kinds_on(connector: ConnectorKind) -> Vec<QueryKind> {
    match connector {
        ConnectorKind::Mongodb => vec![QueryKind::Mongodb],
        ConnectorKind::Elasticsearch => vec![QueryKind::Elasticsearch],
        k if k.is_sql() => vec![QueryKind::Sql],
        _ => vec![QueryKind::Http, QueryKind::Graphql],
    }
}

/// A connector was picked: a request it does not understand starts again.
pub fn set_connector_kind(q: &mut NamedQuery, connector: Option<ConnectorKind>) {
    let kinds = kinds_on(connector.unwrap_or(ConnectorKind::Rest));
    if !kinds.contains(&q.kind) {
        set_kind(q, kinds[0]);
    }
}

/// `50`, or `{{size}}` as it is written.
fn size(text: &str) -> Option<Value> {
    let text = text.trim();
    match text.parse::<u64>() {
        _ if text.is_empty() => None,
        Ok(n) => Some(n.into()),
        Err(_) => Some(text.into()),
    }
}

#[component]
pub fn RequestFields(
    query: NamedQuery,
    /// The kinds the system it calls understands.
    kinds: Vec<QueryKind>,
    can_write: bool,
    on_change: EventHandler<NamedQuery>,
) -> Element {
    let mut now = use_signal(|| query.clone());
    if *now.peek() != query {
        now.set(query.clone());
    }
    let edit: Edit = use_callback(move |f: Box<dyn FnOnce(&mut NamedQuery)>| {
        let mut next = now.peek().clone();
        f(&mut next);
        on_change.call(next);
    });
    let kind = query.kind;
    let missing = query.undeclared();
    rsx! {
        div { class: "space-y-4",
            if kinds.len() > 1 {
                div {
                    label { class: FIELD_LABEL, r#for: "nr-kind", {t!("nr-kind")} }
                    select {
                        id: "nr-kind",
                        class: INPUT,
                        disabled: !can_write,
                        onchange: move |e| {
                            let to = if e.value() == "graphql" {
                                QueryKind::Graphql
                            } else {
                                QueryKind::Http
                            };
                            edit.call(Box::new(move |q| set_kind(q, to)));
                        },
                        option { value: "http", selected: kind == QueryKind::Http, "HTTP" }
                        option {
                            value: "graphql",
                            selected: kind == QueryKind::Graphql,
                            "GraphQL"
                        }
                    }
                }
            }
            match kind {
                QueryKind::Sql => rsx! {
                    SqlFields { query: query.clone(), can_write, edit }
                },
                QueryKind::Http => rsx! {
                    HttpFields {
                        request: query.request.clone().unwrap_or_default(),
                        reads: query.mode == QueryMode::Read,
                        can_write,
                        edit,
                    }
                },
                QueryKind::Mongodb => rsx! {
                    MongodbFields {
                        request: query.mongodb.clone().unwrap_or_default(),
                        can_write,
                        edit,
                    }
                },
                QueryKind::Elasticsearch => rsx! {
                    SearchFields {
                        request: query.elasticsearch.clone().unwrap_or_default(),
                        can_write,
                        edit,
                    }
                },
                QueryKind::Graphql => rsx! {
                    GraphqlFields {
                        request: query.graphql.clone().unwrap_or_default(),
                        can_write,
                        edit,
                    }
                },
            }
            fieldset { class: "space-y-2",
                legend { class: FIELD_LABEL, {t!("nr-params")} }
                p { class: "text-xs text-slate", {t!("nr-params-help")} }
                for (i, p) in query.params.iter().cloned().enumerate() {
                    ParamRow {
                        key: "{i}-{query.params.len()}",
                        index: i,
                        param: p,
                        can_write,
                        edit,
                    }
                }
                if can_write {
                    div { class: "flex flex-wrap gap-2",
                        for name in missing {
                            button {
                                key: "{name}",
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: {
                                    let name = name.clone();
                                    move |_| add_param(edit, name.clone())
                                },
                                icons::Plus { class: "h-4 w-4" }
                                span { class: "font-mono", "{name}" }
                            }
                        }
                        button {
                            class: BTN_GHOST,
                            r#type: "button",
                            onclick: move |_| add_param(edit, String::new()),
                            {t!("nr-param-add")}
                        }
                    }
                }
            }
            if matches!(kind, QueryKind::Http | QueryKind::Graphql) {
                div {
                    label { class: FIELD_LABEL, r#for: "nr-records", {t!("nr-records")} }
                    input {
                        id: "nr-records",
                        class: "{INPUT} font-mono",
                        placeholder: "/data/items",
                        disabled: !can_write,
                        value: "{query.records}",
                        oninput: move |e| {
                            let v = e.value().trim().to_string();
                            edit.call(Box::new(move |q| q.records = v));
                        },
                    }
                    p { class: FIELD_HELP, {t!("nr-records-help")} }
                }
                if query.mode == QueryMode::Read {
                    PagingFields {
                        direct: query.connector.is_empty(),
                        paging: query.paging.clone(),
                        graphql: kind == QueryKind::Graphql,
                        can_write,
                        edit,
                    }
                }
            }
        }
    }
}

fn add_param(edit: Edit, name: String) {
    edit.call(Box::new(move |q| {
        q.params.push(NamedParam {
            name,
            kind: ParamKind::Text,
            values: Vec::new(),
            optional: false,
            default: None,
            description: String::new(),
        });
    }));
}

#[component]
fn SqlFields(query: NamedQuery, can_write: bool, edit: Edit) -> Element {
    let writes = query.mode == QueryMode::Write;
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-sql", "SQL" }
            textarea {
                id: "nr-sql",
                class: "{INPUT} font-mono",
                rows: 8,
                spellcheck: "false",
                placeholder: "SELECT * FROM orders WHERE customer = {{{{customer}}}}",
                disabled: !can_write,
                value: "{query.sql}",
                oninput: move |e| {
                    let v = e.value();
                    edit.call(Box::new(move |q| q.sql = v));
                },
            }
            p { class: FIELD_HELP, {t!("nr-sql-help")} }
            if query.on_tables() {
                p { class: FIELD_HELP, {t!("nr-tables-help")} }
            }
        }
        if !query.on_tables() {
            label { class: "flex items-center gap-2 text-sm text-ink",
                input {
                    r#type: "checkbox",
                    disabled: !can_write,
                    checked: writes,
                    onchange: move |e| {
                        let mode = if e.checked() { QueryMode::Write } else { QueryMode::Read };
                        edit.call(Box::new(move |q| q.mode = mode));
                    },
                }
                {t!("nr-sql-writes")}
            }
        }
    }
}

#[component]
fn HttpFields(request: HttpRequest, reads: bool, can_write: bool, edit: Edit) -> Element {
    let method = request.method;
    rsx! {
        div { class: "grid grid-cols-[7rem_1fr] gap-3",
            div {
                label { class: FIELD_LABEL, r#for: "nr-method", {t!("nr-method")} }
                select {
                    id: "nr-method",
                    class: INPUT,
                    disabled: !can_write,
                    onchange: move |e| {
                        let to = METHODS
                            .iter()
                            .find(|m| m.1 == e.value()) // A GET reads, everything else may change something.
                            .map_or(HttpMethod::Get, |m| m.0);
                        edit.call(
                            Box::new(move |q| {
                                http(q).method = to;
                                if to == HttpMethod::Get {
                                    q.mode = QueryMode::Read;
                                    http(q).body = None;
                                } else {
                                    q.mode = QueryMode::Write;
                                    q.paging = None;
                                }
                            }),
                        );
                    },
                    for (m, name) in METHODS {
                        option {
                            key: "{name}",
                            value: name,
                            selected: m == method,
                            {name}
                        }
                    }
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "nr-path", {t!("nr-path")} }
                input {
                    id: "nr-path",
                    class: "{INPUT} font-mono",
                    placeholder: "/projects/{{{{project}}}}/pipelines",
                    disabled: !can_write,
                    value: "{request.path}",
                    oninput: move |e| {
                        let v = e.value().trim().to_string();
                        edit.call(Box::new(move |q| http(q).path = v));
                    },
                }
            }
        }
        LinesField {
            id: "nr-query",
            label: t!("nr-query").to_string(),
            help: t!("nr-query-help").to_string(),
            initial: request.query.clone(),
            can_write,
            on_change: move |v| edit.call(Box::new(move |q| http(q).query = v)),
        }
        if method != HttpMethod::Get {
            JsonField {
                id: "nr-body",
                label: t!("nr-body").to_string(),
                help: t!("nr-body-help").to_string(),
                initial: request.body.clone(),
                can_write,
                on_change: move |v| edit.call(Box::new(move |q| http(q).body = v)),
            }
        }
        // A search that changes nothing may be declared a read (D1286).
        if method == HttpMethod::Post {
            label { class: "flex items-center gap-2 text-sm text-ink",
                input {
                    r#type: "checkbox",
                    disabled: !can_write,
                    checked: reads,
                    onchange: move |e| {
                        let read = e.checked();
                        edit.call(Box::new(move |q| set_post_read(q, read)));
                    },
                }
                {t!("nr-post-reads")}
            }
            p { class: FIELD_HELP, {t!("nr-post-reads-help")} }
        }
        LinesField {
            id: "nr-headers",
            label: t!("nr-headers").to_string(),
            help: t!("nr-headers-help").to_string(),
            initial: request.headers.clone(),
            can_write,
            on_change: move |v| edit.call(Box::new(move |q| http(q).headers = v)),
        }
    }
}

/// A `POST` declared a read may page; a write never does.
fn set_post_read(q: &mut NamedQuery, read: bool) {
    q.mode = if read {
        QueryMode::Read
    } else {
        QueryMode::Write
    };
    if !read {
        q.paging = None;
    }
}

#[component]
fn MongodbFields(request: MongoQuery, can_write: bool, edit: Edit) -> Element {
    fn mongodb(q: &mut NamedQuery) -> &mut MongoQuery {
        q.mongodb.get_or_insert_default()
    }
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-mongodb-collection", {t!("nr-mongodb-collection")} }
            input {
                id: "nr-mongodb-collection",
                class: "{INPUT} font-mono",
                placeholder: "orders",
                disabled: !can_write,
                value: "{request.collection}",
                oninput: move |e| {
                    let v = e.value().trim().to_string();
                    edit.call(Box::new(move |q| mongodb(q).collection = v));
                },
            }
        }
        div {
            label { class: FIELD_LABEL, r#for: "nr-mongodb-pipeline", {t!("nr-mongodb-pipeline")} }
            textarea {
                id: "nr-mongodb-pipeline",
                class: "{INPUT} font-mono",
                rows: 10,
                spellcheck: "false",
                placeholder: r#"[{{"$match": {{"status": "{{{{status}}}}"}}}}, {{"$sort": {{"total": -1}}}}]"#,
                disabled: !can_write,
                value: "{request.pipeline}",
                oninput: move |e| {
                    let v = e.value();
                    edit.call(Box::new(move |q| mongodb(q).pipeline = v));
                },
            }
            p { class: FIELD_HELP, {t!("nr-mongodb-pipeline-help")} }
        }
        KeptFields {
            columns: request.columns.clone(),
            can_write,
            on_change: move |v| edit.call(Box::new(move |q| mongodb(q).columns = v)),
        }
    }
}

#[component]
fn KeptFields(
    columns: Vec<String>,
    can_write: bool,
    on_change: EventHandler<Vec<String>>,
) -> Element {
    // The text stays as typed: a comma being written is not a column yet.
    let mut text = use_signal(|| columns.join(", "));
    let split = |text: &str| -> Vec<String> {
        let names = text.split(',').map(str::trim).filter(|c| !c.is_empty());
        names.map(str::to_string).collect()
    };
    if split(&text.peek()) != columns {
        text.set(columns.join(", "));
    }
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-columns", {t!("nr-columns")} }
            input {
                id: "nr-columns",
                class: "{INPUT} font-mono",
                placeholder: "_id, total, customer.name",
                disabled: !can_write,
                value: "{text}",
                oninput: move |e| {
                    let v = split(&e.value());
                    text.set(e.value());
                    on_change.call(v);
                },
            }
            p { class: FIELD_HELP, {t!("nr-columns-help")} }
        }
    }
}

#[component]
fn SearchFields(request: SearchQuery, can_write: bool, edit: Edit) -> Element {
    fn search(q: &mut NamedQuery) -> &mut SearchQuery {
        q.elasticsearch.get_or_insert_default()
    }
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-search-index", {t!("nr-search-index")} }
            input {
                id: "nr-search-index",
                class: "{INPUT} font-mono",
                placeholder: "logs-*",
                disabled: !can_write,
                value: "{request.index}",
                oninput: move |e| {
                    let v = e.value().trim().to_string();
                    edit.call(Box::new(move |q| search(q).index = v));
                },
            }
            p { class: FIELD_HELP, {t!("nr-search-index-help")} }
        }
        div {
            label { class: FIELD_LABEL, r#for: "nr-search-body", {t!("nr-search-body")} }
            textarea {
                id: "nr-search-body",
                class: "{INPUT} font-mono",
                rows: 10,
                spellcheck: "false",
                placeholder: r#"{{"query": {{"term": {{"status": "{{{{status}}}}"}}}}, "sort": [{{"total": "desc"}}]}}"#,
                disabled: !can_write,
                value: "{request.search}",
                oninput: move |e| {
                    let v = e.value();
                    edit.call(Box::new(move |q| search(q).search = v));
                },
            }
            p { class: FIELD_HELP, {t!("nr-search-body-help")} }
        }
        KeptFields {
            columns: request.columns.clone(),
            can_write,
            on_change: move |v| edit.call(Box::new(move |q| search(q).columns = v)),
        }
    }
}

#[component]
fn GraphqlFields(request: GraphqlRequest, can_write: bool, edit: Edit) -> Element {
    let variables = (!request.variables.is_empty()).then(|| request.variables.clone().into());
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-graphql", {t!("nr-graphql")} }
            textarea {
                id: "nr-graphql",
                class: "{INPUT} font-mono",
                rows: 8,
                spellcheck: "false",
                placeholder: "query($id: ID!) {{ project(id: $id) {{ name }} }}",
                disabled: !can_write,
                value: "{request.query}",
                oninput: move |e| {
                    let v = e.value();
                    edit.call(
                        Box::new(move |q| {
                            // The document says itself whether it writes.
                            q.mode = match v.trim_start().starts_with("mutation") {
                                true => QueryMode::Write,
                                false => QueryMode::Read,
                            };
                            graphql(q).query = v;
                        }),
                    );
                },
            }
            p { class: FIELD_HELP, {t!("nr-graphql-help")} }
        }
        JsonField {
            id: "nr-variables",
            label: t!("nr-variables").to_string(),
            help: t!("nr-body-help").to_string(),
            initial: variables,
            can_write,
            on_change: move |v: Option<Value>| {
                let map = v.and_then(|v| v.as_object().cloned()).unwrap_or_default();
                edit.call(Box::new(move |q| graphql(q).variables = map));
            },
        }
        div {
            label { class: FIELD_LABEL, r#for: "nr-graphql-path", {t!("nr-path")} }
            input {
                id: "nr-graphql-path",
                class: "{INPUT} font-mono",
                placeholder: "/graphql",
                disabled: !can_write,
                value: "{request.path}",
                oninput: move |e| {
                    let v = e.value().trim().to_string();
                    edit.call(Box::new(move |q| graphql(q).path = v));
                },
            }
        }
    }
}

/// `name: value`, one per line. The text stays as typed.
#[component]
fn LinesField(
    id: String,
    label: String,
    help: String,
    initial: BTreeMap<String, String>,
    can_write: bool,
    on_change: EventHandler<BTreeMap<String, String>>,
) -> Element {
    let mut text = use_signal(|| {
        let lines = initial.iter().map(|(k, v)| format!("{k}: {v}"));
        lines.collect::<Vec<_>>().join("\n")
    });
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "{id}", "{label}" }
            textarea {
                id: "{id}",
                class: "{INPUT} font-mono",
                rows: 3,
                spellcheck: "false",
                disabled: !can_write,
                value: "{text}",
                oninput: move |e| {
                    text.set(e.value());
                    on_change.call(lines(&e.value()));
                },
            }
            p { class: FIELD_HELP, "{help}" }
        }
    }
}

fn lines(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (k, v) = l.split_once(':').unwrap_or((l, ""));
            (k.trim().to_string(), v.trim().to_string())
        })
        .collect()
}

/// A JSON typed by hand; what does not read as JSON is said, and goes as a text.
#[component]
fn JsonField(
    id: String,
    label: String,
    help: String,
    initial: Option<Value>,
    can_write: bool,
    on_change: EventHandler<Option<Value>>,
) -> Element {
    let mut text = use_signal(|| match &initial {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
    });
    let odd =
        !text.read().trim().is_empty() && serde_json::from_str::<Value>(&text.read()).is_err();
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "{id}", "{label}" }
            textarea {
                id: "{id}",
                class: "{INPUT} font-mono",
                rows: 5,
                spellcheck: "false",
                placeholder: "{{ \"title\": \"{{{{title}}}}\" }}",
                disabled: !can_write,
                value: "{text}",
                oninput: move |e| {
                    let typed = e.value();
                    let value = match serde_json::from_str(&typed) {
                        _ if typed.trim().is_empty() => None,
                        Ok(v) => Some(v),
                        Err(_) => Some(typed.clone().into()),
                    };
                    text.set(typed);
                    on_change.call(value);
                },
            }
            if odd {
                p { class: FIELD_ERROR, role: "status", {t!("nr-json-odd")} }
            } else {
                p { class: FIELD_HELP, "{help}" }
            }
        }
    }
}

#[component]
fn ParamRow(index: usize, param: NamedParam, can_write: bool, edit: Edit) -> Element {
    // The list of a choice stays as typed: `a, ` is on its way to `a, b`.
    let mut choices = use_signal(|| param.values.join(", "));
    let change = move |f: Box<dyn FnOnce(&mut NamedParam)>| {
        edit.call(Box::new(move |q| {
            if let Some(p) = q.params.get_mut(index) {
                f(p);
            }
        }));
    };
    let default = param.default.as_ref().map(raw).unwrap_or_default();
    rsx! {
        div { class: "space-y-2 rounded-lg border border-line p-3",
            div { class: "grid grid-cols-[1fr_1fr_auto] items-center gap-2",
                input {
                    class: "{INPUT} font-mono",
                    aria_label: t!("nr-param-name"),
                    placeholder: t!("nr-param-name"),
                    disabled: !can_write,
                    value: "{param.name}",
                    oninput: move |e| {
                        let v = e.value().trim().to_string();
                        change(Box::new(move |p| p.name = v));
                    },
                }
                select {
                    class: INPUT,
                    aria_label: t!("nr-param-type"),
                    disabled: !can_write,
                    onchange: move |e| {
                        let k = e.value().parse().ok().and_then(|i: usize| PARAM_KINDS.get(i)).copied();
                        change(
                            Box::new(move |p| {
                                p.kind = k.unwrap_or(ParamKind::Text);
                                if p.kind != ParamKind::Choice {
                                    p.values.clear();
                                }
                            }),
                        );
                    },
                    for (i, k) in PARAM_KINDS.into_iter().enumerate() {
                        option {
                            key: "{i}",
                            value: "{i}",
                            selected: k == param.kind,
                            {kind_label(k)}
                        }
                    }
                }
                if can_write {
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        aria_label: t!("common-delete"),
                        title: t!("common-delete"),
                        onclick: move |_| {
                            edit.call(
                                Box::new(move |q| {
                                    if index < q.params.len() {
                                        q.params.remove(index);
                                    }
                                }),
                            );
                        },
                        icons::X { class: "h-4 w-4" }
                    }
                }
            }
            if param.kind == ParamKind::Choice {
                input {
                    class: INPUT,
                    aria_label: t!("nr-param-values"),
                    placeholder: t!("nr-param-values"),
                    disabled: !can_write,
                    value: "{choices}",
                    oninput: move |e| {
                        choices.set(e.value());
                        let v: Vec<String> = e
                            .value()
                            .split(',')
                            .map(|v| v.trim().to_string())
                            .filter(|v| !v.is_empty())
                            .collect();
                        change(Box::new(move |p| p.values = v));
                    },
                }
            }
            div { class: "grid grid-cols-[1fr_auto] items-center gap-3",
                input {
                    class: INPUT,
                    aria_label: t!("nr-param-default"),
                    placeholder: t!("nr-param-default"),
                    disabled: !can_write || param.optional,
                    value: "{default}",
                    oninput: move |e| {
                        let v = e.value();
                        change(
                            Box::new(move |p| {
                                p.default = super::typed(p.kind, &v);
                            }),
                        );
                    },
                }
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "checkbox",
                        disabled: !can_write,
                        checked: param.optional,
                        onchange: move |e| {
                            let on = e.checked();
                            change(
                                Box::new(move |p| {
                                    p.optional = on;
                                    if on {
                                        p.default = None;
                                    }
                                }),
                            );
                        },
                    }
                    {t!("nr-param-optional")}
                }
            }
        }
    }
}

#[component]
fn PagingFields(
    paging: Option<QueryPaging>,
    graphql: bool,
    /// Written in a node at an address of its own (D1237).
    direct: bool,
    can_write: bool,
    edit: Edit,
) -> Element {
    let own = paging.clone();
    let now = paging.unwrap_or_default();
    let set = move |f: Box<dyn FnOnce(&mut QueryPaging)>| {
        edit.call(Box::new(move |q| f(q.paging.get_or_insert_default())));
    };
    let pages = own.is_some() && now.paging != Paging::None;
    let by_number = matches!(now.paging, Paging::Page | Paging::Offset);
    let text = |v: &Option<Value>| v.as_ref().map(raw).unwrap_or_default();
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-paging", {t!("nr-paging")} }
            select {
                id: "nr-paging",
                class: INPUT,
                disabled: !can_write,
                onchange: move |e| {
                    let to = e.value().parse().ok().and_then(|i: usize| PAGINGS.get(i)).copied();
                    edit.call(
                        Box::new(move |q| {
                            q.paging = to
                                .map(|paging| QueryPaging {
                                    paging,
                                    ..Default::default()
                                });
                        }),
                    );
                },
                option { value: "", selected: own.is_none(),
                    // An address of its own has no connector to take the pages from.
                    if direct {
                        {t!("nr-paging-none")}
                    } else {
                        {t!("nr-paging-connector")}
                    }
                }
                for (i, p) in PAGINGS.into_iter().enumerate() {
                    if !(direct && p == Paging::None)
                        && (!graphql || matches!(p, Paging::None | Paging::Cursor))
                    {
                        option {
                            key: "{i}",
                            value: "{i}",
                            selected: own.is_some() && p == now.paging,
                            {paging_label(p)}
                        }
                    }
                }
            }
        }
        if pages {
            div { class: "grid gap-3 sm:grid-cols-2",
                if by_number {
                    Short {
                        label: t!("nr-paging-page-param").to_string(),
                        placeholder: "page",
                        value: now.page_param.clone(),
                        can_write,
                        on_change: move |v| set(Box::new(move |p| p.page_param = v)),
                    }
                }
                if now.paging == Paging::Cursor {
                    Short {
                        label: t!("nr-paging-cursor-param").to_string(),
                        placeholder: "after",
                        value: now.cursor_param.clone(),
                        can_write,
                        on_change: move |v| set(Box::new(move |p| p.cursor_param = v)),
                    }
                    Short {
                        label: t!("nr-paging-cursor-pointer").to_string(),
                        placeholder: "/data/pageInfo/endCursor",
                        value: now.cursor_pointer.clone(),
                        can_write,
                        on_change: move |v| set(Box::new(move |p| p.cursor_pointer = v)),
                    }
                }
                if !graphql {
                    Short {
                        label: t!("nr-paging-size-param").to_string(),
                        placeholder: "per_page",
                        value: now.size_param.clone(),
                        can_write,
                        on_change: move |v| set(Box::new(move |p| p.size_param = v)),
                    }
                    Short {
                        label: t!("nr-paging-size").to_string(),
                        placeholder: "50",
                        value: text(&now.page_size),
                        can_write,
                        on_change: move |v: String| set(Box::new(move |p| p.page_size = size(&v))),
                    }
                }
                Short {
                    label: t!("nr-paging-max").to_string(),
                    placeholder: "5",
                    value: text(&now.max_pages),
                    can_write,
                    on_change: move |v: String| set(Box::new(move |p| p.max_pages = size(&v))),
                }
            }
            p { class: FIELD_HELP, {t!("nr-paging-help")} }
        }
    }
}

#[component]
fn Short(
    label: String,
    placeholder: String,
    value: String,
    can_write: bool,
    on_change: EventHandler<String>,
) -> Element {
    rsx! {
        label { class: "block",
            span { class: FIELD_LABEL, "{label}" }
            input {
                class: "{INPUT} font-mono",
                placeholder: "{placeholder}",
                disabled: !can_write,
                value: "{value}",
                oninput: move |e| on_change.call(e.value().trim().to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_sizes_read_what_was_typed() {
        let l = lines("status: {{status}}\n\n at : 10:30 \nflag");
        assert_eq!(l["status"], "{{status}}");
        assert_eq!((l["at"].as_str(), l["flag"].as_str()), ("10:30", ""));
        assert_eq!(size(" 50 "), Some(50.into()));
        assert_eq!(size("{{size}}"), Some("{{size}}".into()));
        assert_eq!(size(""), None);
    }

    #[test]
    fn another_kind_drops_what_only_the_old_one_had() {
        let mut q = NamedQuery {
            sql: "SELECT 1".into(),
            ..Default::default()
        };
        set_kind(&mut q, QueryKind::Http);
        assert!(q.sql.is_empty() && q.request.is_some());
        q.request.as_mut().unwrap().path = "/x".into();
        set_kind(&mut q, QueryKind::Http);
        assert_eq!(
            q.request.as_ref().unwrap().path,
            "/x",
            "the same kind keeps it"
        );
        set_kind(&mut q, QueryKind::Graphql);
        assert!(q.request.is_none() && q.graphql.is_some());
        set_connector_kind(&mut q, Some(ConnectorKind::Rest));
        assert!(q.graphql.is_some(), "a kind it understands stays");
        set_connector_kind(&mut q, Some(ConnectorKind::Mongodb));
        assert!(q.graphql.is_none() && q.mongodb.is_some());
        set_connector_kind(&mut q, Some(ConnectorKind::Mysql));
        assert!(q.mongodb.is_none() && q.kind == QueryKind::Sql);
    }
}

/// The filters of a dashboard (viz.md D1186): declared like the parameters of a request.
#[component]
pub fn FilterList(
    filters: Vec<NamedParam>,
    can_write: bool,
    on_change: EventHandler<Vec<NamedParam>>,
) -> Element {
    let mut now = use_signal(|| filters.clone());
    if *now.peek() != filters {
        now.set(filters.clone());
    }
    let edit: Edit = use_callback(move |f: Box<dyn FnOnce(&mut NamedQuery)>| {
        let mut next = NamedQuery {
            params: now.peek().clone(),
            ..Default::default()
        };
        f(&mut next);
        on_change.call(next.params);
    });
    let count = filters.len();
    rsx! {
        fieldset { class: "space-y-2",
            legend { class: FIELD_LABEL, {t!("chart-filters")} }
            p { class: "text-xs text-slate", {t!("chart-filters-help")} }
            for (i, p) in filters.into_iter().enumerate() {
                ParamRow {
                    key: "{i}-{count}",
                    index: i,
                    param: p,
                    can_write,
                    edit,
                }
            }
            if can_write {
                button {
                    class: BTN_GHOST,
                    r#type: "button",
                    "data-testid": "filter-add",
                    onclick: move |_| add_param(edit, String::new()),
                    icons::Plus { class: "h-4 w-4" }
                    {t!("chart-filter-add")}
                }
            }
        }
    }
}

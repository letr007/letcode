use super::*;

#[test]
fn strict_schema_lists_every_property_as_required() {
    let spec = WebSearchTool.spec();
    let properties = spec.parameters["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<std::collections::BTreeSet<String>>();
    let required: std::collections::BTreeSet<String> = spec.parameters["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    assert_eq!(
        properties, required,
        "strict schema requires every property to be listed in required"
    );
}

#[test]
fn parses_bing_results_and_unwraps_redirect_links() {
    let html = r#"<ol id="b_results"><li class="b_algo" data-id="1"><h2><a target="_blank" href="https://example.com/rust?a=1&amp;b=2">Rust <strong>lang</strong> &amp; guide</a></h2><div class="b_caption"><p class="b_lineclamp2">Learn Rust safely.</p></div></li><li class="b_algo" data-id="2"><h2><a href="https://www.bing.com/ck/a?!&amp;&amp;p=x&amp;u=a1aHR0cHM6Ly9leGFtcGxlLm9yZy9kb2Nz&amp;ntb=1">Docs</a></h2><p>Official docs</p></li></ol>"#;
    let hits = parse_bing_results(html);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].title, "Rust lang & guide");
    assert_eq!(hits[0].url, "https://example.com/rust?a=1&b=2");
    assert_eq!(hits[0].snippet, "Learn Rust safely.");
    assert_eq!(hits[1].url, "https://example.org/docs");
    assert_eq!(hits[1].snippet, "Official docs");
}

#[test]
fn parses_so360_results_by_real_url() {
    let html = r#"<li class="res-recommend-tag-cover"><a href="/s?q=other">其他搜索</a></li><li class="res-list" data-result-type="richsum"><h3   class="res-title"><a href="https://www.so.com/link?m=abc" data-mdurl="https://blog.example.com/post?utm_source=so&amp;a=1">Example <em>Post</em></a></h3><div class="res-rich"><span class="res-list-summary" data-result-summary><em>Tokio</em> summary text &amp; more.</span></div></li>"#;
    let hits = parse_so360_results(html);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Example Post");
    assert_eq!(
        hits[0].url,
        "https://blog.example.com/post?utm_source=so&a=1"
    );
    assert_eq!(hits[0].snippet, "Tokio summary text & more.");
}

#[test]
fn normalizes_result_urls_for_dedupe() {
    assert_eq!(
        normalize_result_url("https://www.Example.com/docs/?utm_source=bing&page=2#top").as_deref(),
        Some("https://example.com/docs?page=2")
    );
}

#[test]
fn rejects_unknown_engines_and_out_of_range_limits() {
    assert!(parse_engines(Some(&json!(["unknown"]))).is_err());
    assert!(parse_engines(Some(&json!([]))).is_err());
    assert!(parse_max_results(Some(&json!(0))).is_err());
    assert!(parse_max_results(Some(&json!(MAX_RESULTS_LIMIT + 1))).is_err());
    assert_eq!(parse_max_results(None).unwrap(), DEFAULT_MAX_RESULTS);
}

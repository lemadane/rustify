#[cfg(feature = "cache")]
#[tokio::test(start_paused = true)]
async fn cache_expiry_bounds_replacement_and_invalidation_races() {
    use rustify_ecosystem::cache::MemoryCache;
    use std::time::Duration;
    let cache = MemoryCache::new(1, 4).unwrap();
    assert!(MemoryCache::new(0, 4).is_err());
    let token = cache.token();
    cache.insert("a", "one", Duration::from_secs(2)).unwrap();
    assert!(cache.insert("b", "two", Duration::from_secs(2)).is_err());
    assert!(cache.insert("a", "large", Duration::from_secs(2)).is_err());
    cache.insert("a", "new", Duration::from_secs(2)).unwrap();
    assert_eq!(cache.get("a").unwrap(), "new");
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(cache.get("a").is_some());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(cache.get("a").is_none());
    cache.invalidate("a");
    assert!(
        !cache
            .insert_if_current("a", "old", Duration::from_secs(1), &token)
            .unwrap()
    );
    let token = cache.token();
    assert!(
        cache
            .insert_if_current("a", "new", Duration::from_secs(1), &token)
            .unwrap()
    );
    cache.clear();
    assert!(cache.get("a").is_none());
    assert!(
        !cache
            .insert_if_current("a", "old", Duration::from_secs(1), &token)
            .unwrap()
    );
    assert!(cache.insert("a", "x", Duration::ZERO).is_err());
}
#[cfg(feature = "templates")]
#[test]
fn templates_escape_strict_values_and_bound_output_and_execution() {
    use rustify_ecosystem::templates::Templates;
    use serde_json::json;
    let templates = Templates::new([("page", "<p>{{ value }}</p>")], 1000, 1000).unwrap();
    let rendered = templates
        .render("page", json!({"value": "<script>&\""}))
        .unwrap();
    assert!(rendered.starts_with("<p>&lt;script&gt;&amp;"));
    assert!(!rendered.contains("<script>"));
    assert!(templates.render("page", json!({})).is_err());
    assert!(templates.render("missing", json!({})).is_err());
    assert!(Templates::new([("bad", "{% if %}")], 100, 100).is_err());
    let limited = Templates::new([("large", "123456")], 5, 100).unwrap();
    assert!(limited.render("large", json!({})).is_err());
    let fuel = Templates::new(
        [("loop", "{% for n in range(10000) %}x{% endfor %}")],
        20000,
        10,
    )
    .unwrap();
    assert!(fuel.render("loop", json!({})).is_err());
}

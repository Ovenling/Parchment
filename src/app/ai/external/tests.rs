use super::*;

#[test]
fn web_tools_block_local_addresses_and_require_one_argument() {
    let cancel = AtomicBool::new(false);
    for url in [
        "file:///etc/passwd",
        "https://test:password@example.org",
        "http://localhost",
        "http://169.254.169.254",
        "http://[::ffff:127.0.0.1]",
        "http://10.0.0.1",
        "http://[::1]",
        "http://127.0.0.1",
        "https://printer.local",
        "http://192.168.0.2",
    ] {
        let target = bookmark_url(url);
        assert!(target.as_ref().is_none_or(|u| !public_web_url(u)), "{url}");
    }
    assert!(execute("web_search", &json!({"query":"foo","extra":"bar"}), &cancel).is_err());
    assert!(
        execute(
            "bash",
            &json!({"command":"printf ok"}),
            &AtomicBool::new(true)
        )
        .is_err()
    );
}

#[test]
fn html_is_text_only_and_results_unwrap_public_destinations() -> Result<()> {
    let url = Url::parse("https://example.org/")?;
    let doc = document(
        &url,
        r#"<title>Reference</title><main>Read <script>private</script><style>hidden</style><a href="/next">Next</a> <i hidden>invisible</i></main>"#,
    );
    assert_eq!(doc["text"], "Read Next");
    assert_eq!(doc["links"][0]["url"], "https://example.org/next");
    let result = search_results(
        &url,
        r#"<div class="result"><a class="result__a" href="/l/?uddg=https%3A%2F%2Fother.example.org%2F">Title</a><p class="result__snippet">Test snippet</p></div>"#,
    )?;
    assert_eq!(result["results"][0]["url"], "https://other.example.org/");
    assert_eq!(result["results"][0]["snippet"], "Test snippet");
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn bash_is_bounded_and_reports_the_exit_status() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cancel = AtomicBool::new(false);
    let out = bash_in(
        "printf 'one'; printf ' two' >&2; exit 7",
        &cancel,
        dir.path(),
    )?;
    assert_eq!(out["exit_code"], 7);
    assert_eq!(out["output"], "one two");
    assert!(bash_in("printf '%70000s' x", &cancel, dir.path()).is_err());
    std::thread::scope(|scope| {
        let _signal = scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(60));
            cancel.store(true, Ordering::Release);
        });
        let error = bash_in("sleep 5 | cat", &cancel, dir.path()).unwrap_err();
        assert_eq!(error.to_string(), "Cancelled");
    });
    Ok(())
}

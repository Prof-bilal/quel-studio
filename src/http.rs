use std::sync::LazyLock;
use std::time::Duration;

static SHARED_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .expect("shared reqwest client")
});

pub fn shared_http_client() -> &'static reqwest::Client {
    &SHARED_HTTP_CLIENT
}

pub async fn send_with_transient_retry(
    build_req: impl Fn() -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, reqwest::Error> {
    const BACKOFF_MS: [u64; 2] = [250, 750];
    let mut attempt = 0usize;
    loop {
        let resp = build_req().send().await?;
        let code = resp.status().as_u16();
        if matches!(code, 429 | 502 | 503) && attempt < BACKOFF_MS.len() {
            tokio::time::sleep(Duration::from_millis(BACKOFF_MS[attempt])).await;
            attempt += 1;
            continue;
        }
        return Ok(resp);
    }
}

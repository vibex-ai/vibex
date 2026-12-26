//! IM chat channel host.
//!
//! The service owns channel configuration, pairing, session bindings, approval
//! actions, and the Telegram transport. It talks to the authoritative Agent
//! runtime through [`ImAgentPort`] so it can be tested without ACP processes.

mod adapter;
mod agent_port;
mod elicitation;
mod error;
mod i18n;
mod lag;
mod lark;
mod limits;
mod markdown;
mod outbox;
mod plugin_bridge;
mod render;
mod service;
mod telegram;
mod types;

pub use adapter::ImAdapter;
pub use agent_port::{AdministrativeAgent, ImAgentPort};
pub use error::{ImError, ImResult};
pub use i18n::ImLocale;
pub use lark::LarkAdapter;
pub use markdown::to_telegram_html;
pub use plugin_bridge::{PluginImAdapter, PluginImTransport};
pub use render::{
    forge_ci_watch_notice, forge_issue_comment_approval_card, forge_pr_merge_approval_card,
};
pub use service::{ImChannelService, ImChannelServiceConfig};
pub use telegram::TelegramAdapter;
pub use types::{
    ImButton, ImCallback, ImChatType, ImCommandSpec, ImInboundEvent, ImSentMessage, ImTarget,
    ImThreadTarget,
};

const MAX_IM_HTTP_REDIRECTS: usize = 5;

fn is_local_or_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || a == 0
        || ip.is_broadcast()
        || (a == 100 && (64..=127).contains(&b))
}

fn is_local_or_private_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_local_or_private_ipv4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
}

fn is_local_or_private_host(url: &reqwest::Url) -> bool {
    let Some(raw_host) = url.host_str() else {
        return false;
    };
    if let Some(v6_str) = raw_host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return v6_str
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(is_local_or_private_ipv6);
    }
    if let Ok(v4) = raw_host.parse::<std::net::Ipv4Addr>() {
        return is_local_or_private_ipv4(v4);
    }
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || matches!(
            host.as_str(),
            "metadata.google.internal" | "metadata.goog" | "instance-data"
        )
}

fn im_http_redirect_allowed(
    previous: &[reqwest::Url],
    target: &reqwest::Url,
) -> Result<(), &'static str> {
    if previous.len() > MAX_IM_HTTP_REDIRECTS {
        return Err("too many IM HTTP redirects");
    }
    if !matches!(target.scheme(), "http" | "https") {
        return Err("unsupported IM HTTP redirect scheme");
    }
    if target.host_str().is_none() {
        return Err("IM HTTP redirect target is missing a host");
    }
    if let Some(prev) = previous.last() {
        if prev.scheme() == "https" && target.scheme() == "http" {
            return Err("HTTPS-to-HTTP redirect downgrade blocked");
        }
        if !is_local_or_private_host(prev) && is_local_or_private_host(target) {
            return Err("cross-network redirect to local or private host blocked");
        }
    }
    Ok(())
}

/// SSRF- and HTTPS-downgrade-hardened redirect policy shared by IM channel
/// adapters (`LarkAdapter`, `TelegramAdapter`).
pub(crate) fn im_http_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match im_http_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

#[cfg(test)]
mod redirect_policy_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    #[test]
    fn classifies_local_private_metadata_and_public_hosts() {
        for local in [
            "http://localhost/file",
            "http://sub.localhost:8080/file",
            "http://localhost./file",
            "http://printer.local/file",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://metadata.goog/computeMetadata/v1/",
            "http://instance-data/latest/meta-data/",
            "http://127.0.0.1:8080/file",
            "http://127.255.0.1/file",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/file",
            "http://172.16.0.1/file",
            "http://172.31.255.254/file",
            "http://192.168.1.1/file",
            "http://100.64.0.1/file",
            "http://100.127.255.254/file",
            "http://0.0.0.0/file",
            "http://0.1.2.3/file",
            "http://255.255.255.255/file",
            "http://[::1]:3000/file",
            "http://[::]/file",
            "http://[fc00::1]/file",
            "http://[fd12:3456::1]/file",
            "http://[fe80::1]/file",
            "http://[::ffff:127.0.0.1]/file",
            "http://[::ffff:169.254.169.254]/file",
            "http://[::ffff:10.0.0.1]/file",
        ] {
            let parsed = reqwest::Url::parse(local).expect(local);
            assert!(
                is_local_or_private_host(&parsed),
                "expected {local} to be classified as local/private"
            );
        }

        for public in [
            "https://open.feishu.cn/open-apis/im/v1/messages",
            "https://sf3-cn.feishucdn.com/obj/example/file.png",
            "https://api.telegram.org/bot123/getMe",
            "https://1.1.1.1/file",
            "https://8.8.8.8/file",
            "https://172.32.0.1/file",
            "https://100.63.255.255/file",
            "https://100.128.0.1/file",
            "https://[2606:4700:4700::1111]/file",
            "https://[::ffff:1.1.1.1]/file",
        ] {
            let parsed = reqwest::Url::parse(public).expect(public);
            assert!(
                !is_local_or_private_host(&parsed),
                "expected {public} to be classified as public"
            );
        }
    }

    #[test]
    fn redirect_policy_rules_block_ssrf_downgrades_bad_schemes_and_excess_hops() {
        let feishu = reqwest::Url::parse("https://open.feishu.cn/open-apis/resource").unwrap();
        let feishu_cdn = reqwest::Url::parse("https://sf3-cn.feishucdn.com/obj/asset.png").unwrap();
        let http_cdn = reqwest::Url::parse("http://sf3-cn.feishucdn.com/obj/asset.png").unwrap();
        let local_a = reqwest::Url::parse("http://127.0.0.1:8080/a").unwrap();
        let local_b = reqwest::Url::parse("http://127.0.0.1:8080/b").unwrap();
        let local_https = reqwest::Url::parse("https://127.0.0.1:8443/a").unwrap();
        let metadata = reqwest::Url::parse("https://169.254.169.254/latest/meta-data/").unwrap();
        let gcp_meta =
            reqwest::Url::parse("https://metadata.google.internal/computeMetadata/v1/").unwrap();
        let mapped_v6 = reqwest::Url::parse("https://[::ffff:127.0.0.1]:8443/secret").unwrap();
        let file_url = reqwest::Url::parse("file:///etc/passwd").unwrap();
        let ftp_url = reqwest::Url::parse("ftp://files.example.com/a.bin").unwrap();

        // Allowed: public HTTPS -> public HTTPS CDN and local -> local test redirects.
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &feishu_cdn).is_ok());
        assert!(im_http_redirect_allowed(std::slice::from_ref(&local_a), &local_b).is_ok());
        assert!(im_http_redirect_allowed(std::slice::from_ref(&local_a), &local_https).is_ok());

        // Blocked: HTTPS -> HTTP downgrade (both public and local).
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &http_cdn).is_err());
        assert!(im_http_redirect_allowed(std::slice::from_ref(&local_https), &local_b).is_err());

        // Blocked: public -> loopback / metadata / IPv4-mapped IPv6 (even over HTTPS).
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &local_https).is_err());
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &metadata).is_err());
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &gcp_meta).is_err());
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &mapped_v6).is_err());
        assert!(
            im_http_redirect_allowed(&[local_a.clone(), feishu.clone()], &local_https).is_err()
        );

        // Blocked: non-http(s) schemes.
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &file_url).is_err());
        assert!(im_http_redirect_allowed(std::slice::from_ref(&feishu), &ftp_url).is_err());

        // Hop limit: 5 previous URLs allowed, 6 rejected.
        let five_hops = vec![
            feishu.clone(),
            feishu_cdn.clone(),
            feishu.clone(),
            feishu_cdn.clone(),
            feishu.clone(),
        ];
        assert!(im_http_redirect_allowed(&five_hops, &feishu_cdn).is_ok());
        let mut six_hops = five_hops;
        six_hops.push(feishu_cdn.clone());
        assert!(im_http_redirect_allowed(&six_hops, &feishu).is_err());
    }

    #[tokio::test]
    async fn reqwest_client_blocks_public_to_loopback_without_connecting_and_allows_local_redirect()
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // 1. Public host redirecting 302 -> 127.0.0.1 must fail before connecting to loopback.
        let secret_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind secret loopback listener");
        let secret_addr = secret_listener.local_addr().unwrap();
        let secret_hits = Arc::new(AtomicUsize::new(0));
        let secret_hits_clone = Arc::clone(&secret_hits);
        let secret_server = tokio::spawn(async move {
            while secret_listener.accept().await.is_ok() {
                secret_hits_clone.fetch_add(1, Ordering::SeqCst);
            }
        });

        let origin_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind simulated public origin listener");
        let origin_addr = origin_listener.local_addr().unwrap();
        let origin_server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = origin_listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = socket.read(&mut req).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{secret_addr}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .resolve("open.feishu.cn", origin_addr)
            .redirect(im_http_redirect_policy())
            .build()
            .expect("build IM redirect test client");
        let err = client
            .get(format!(
                "http://open.feishu.cn:{}/open-apis/resource",
                origin_addr.port()
            ))
            .send()
            .await
            .expect_err("public -> loopback 302 redirect must be blocked");
        assert!(err.is_redirect(), "expected redirect error, got {err}");
        assert_eq!(
            secret_hits.load(Ordering::SeqCst),
            0,
            "blocked redirect must never connect to loopback target"
        );
        origin_server.abort();
        secret_server.abort();

        // 2. Local -> local test redirect succeeds.
        let local_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind local redirect listener");
        let local_addr = local_listener.local_addr().unwrap();
        let local_server = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut socket, _)) = local_listener.accept().await {
                    let mut req = [0u8; 2048];
                    let n = socket.read(&mut req).await.unwrap_or(0);
                    let req_text = String::from_utf8_lossy(&req[..n]);
                    if req_text.starts_with("GET /start") {
                        let resp = format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://{local_addr}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else {
                        let body = b"ok-local-redirect";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                    }
                    let _ = socket.shutdown().await;
                }
            }
        });

        let local_body = client
            .get(format!("http://{local_addr}/start"))
            .send()
            .await
            .expect("local -> local redirect should succeed")
            .bytes()
            .await
            .expect("local redirect body");
        assert_eq!(&local_body[..], b"ok-local-redirect");
        local_server.abort();
    }
}

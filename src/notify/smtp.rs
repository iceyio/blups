use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::Timestamp;
use jiff::fmt::rfc2822::DateTimePrinter;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

use super::SendError;

const SMTP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REPLY_LINES: usize = 64;
const MAX_REPLY_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    #[default]
    StartTls,
    Tls,
    None,
}

impl Security {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartTls => "starttls",
            Self::Tls => "tls",
            Self::None => "none",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "tls" => Self::Tls,
            "none" => Self::None,
            _ => Self::StartTls,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: Option<String>,
    pub password: Option<String>,
    pub from: String,
    pub to: String,
}

type Connector = fn() -> Result<TlsConnector, String>;

pub async fn send(config: &SmtpConfig, subject: &str, body: &str) -> Result<(), SendError> {
    send_with(tls_connector, config, subject, body).await
}

async fn send_with(connector: Connector, config: &SmtpConfig, subject: &str, body: &str) -> Result<(), SendError> {
    check_header("host", &config.host)?;
    check_header("from", &config.from)?;
    check_header("to", &config.to)?;
    check_header("subject", subject)?;
    if let Some(user) = &config.username {
        check_header("username", user)?;
    }
    if let Some(pass) = &config.password {
        check_header("password", pass)?;
    }
    tokio::time::timeout(SMTP_TIMEOUT, send_inner(connector, config, subject, body))
        .await
        .map_err(|_| "smtp timed out.".to_string())?
}

fn check_header(field: &str, value: &str) -> Result<(), String> {
    if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(format!("invalid character in {field}."));
    }
    Ok(())
}

fn tls_connector() -> Result<TlsConnector, String> {
    let mut roots = RootCertStore::empty();
    let loaded = rustls_native_certs::load_native_certs();
    for cert in loaded.certs {
        _ = roots.add(cert);
    }
    if roots.is_empty() {
        return Err("no tls root certificates found.".into());
    }
    trusting(roots)
}

fn trusting(roots: RootCertStore) -> Result<TlsConnector, String> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls config failed: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(cfg)))
}

async fn encrypt(
    connector: Connector,
    config: &SmtpConfig,
    tcp: TcpStream,
) -> Result<BufReader<TlsStream<TcpStream>>, String> {
    let server = ServerName::try_from(config.host.clone()).map_err(|_| "invalid smtp host name.".to_string())?;
    let tls = connector()?.connect(server, tcp).await.map_err(|e| format!("smtp tls failed: {e}"))?;
    Ok(BufReader::new(tls))
}

async fn send_inner(connector: Connector, config: &SmtpConfig, subject: &str, body: &str) -> Result<(), SendError> {
    let addr = (config.host.as_str(), config.port);
    let tcp = TcpStream::connect(addr).await.map_err(|e| format!("can't connect to smtp: {e}"))?;
    match config.security {
        Security::Tls => {
            let mut stream = encrypt(connector, config, tcp).await?;
            expect(&mut stream, &[220], "greeting").await?;
            let caps = ehlo(&mut stream).await?;
            finish(&mut stream, &caps, config, subject, body).await
        }
        Security::StartTls => {
            let mut stream = BufReader::new(tcp);
            expect(&mut stream, &[220], "greeting").await?;
            let caps = ehlo(&mut stream).await?;
            if !has_capability(&caps, "STARTTLS") {
                return Err(SendError::refused("smtp server does not support starttls."));
            }
            send_cmd(&mut stream, "STARTTLS").await?;
            expect(&mut stream, &[220], "STARTTLS").await?;
            let mut stream = encrypt(connector, config, stream.into_inner()).await?;
            let caps = ehlo(&mut stream).await?;
            finish(&mut stream, &caps, config, subject, body).await
        }
        Security::None => {
            let mut stream = BufReader::new(tcp);
            expect(&mut stream, &[220], "greeting").await?;
            let caps = ehlo(&mut stream).await?;
            finish(&mut stream, &caps, config, subject, body).await
        }
    }
}

async fn finish<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    caps: &[String],
    config: &SmtpConfig,
    subject: &str,
    body: &str,
) -> Result<(), SendError> {
    if let Some(user) = config.username.as_deref().filter(|u| !u.is_empty()) {
        let pass = config.password.as_deref().unwrap_or("");
        authenticate(stream, caps, user, pass).await?;
    }
    send_cmd(stream, &format!("MAIL FROM:<{}>", config.from)).await?;
    expect(stream, &[250], "MAIL FROM").await?;
    send_cmd(stream, &format!("RCPT TO:<{}>", config.to)).await?;
    expect(stream, &[250, 251], "RCPT TO").await?;
    send_cmd(stream, "DATA").await?;
    expect(stream, &[354], "DATA").await?;

    let message = format_message(&config.from, &config.to, subject, body)?;
    stream.get_mut().write_all(message.as_bytes()).await.map_err(|e| format!("smtp write failed: {e}"))?;
    stream.get_mut().flush().await.map_err(|e| format!("smtp write failed: {e}"))?;
    expect(stream, &[250], "DATA").await?;

    _ = send_cmd(stream, "QUIT").await;
    Ok(())
}

async fn ehlo<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut BufReader<S>) -> Result<Vec<String>, SendError> {
    send_cmd(stream, "EHLO blups").await?;
    let (_, lines) = expect(stream, &[250], "EHLO").await?;
    Ok(lines)
}

async fn authenticate<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    caps: &[String],
    user: &str,
    pass: &str,
) -> Result<(), SendError> {
    let mechs = auth_mechanisms(caps);
    if mechs.iter().any(|m| m == "PLAIN") || mechs.is_empty() {
        let token = STANDARD.encode(format!("\0{user}\0{pass}").as_bytes());
        send_cmd(stream, &format!("AUTH PLAIN {token}")).await?;
        expect(stream, &[235], "AUTH PLAIN").await?;
        return Ok(());
    }
    if mechs.iter().any(|m| m == "LOGIN") {
        send_cmd(stream, "AUTH LOGIN").await?;
        expect(stream, &[334], "AUTH LOGIN").await?;
        send_cmd(stream, &STANDARD.encode(user.as_bytes())).await?;
        expect(stream, &[334], "AUTH LOGIN").await?;
        send_cmd(stream, &STANDARD.encode(pass.as_bytes())).await?;
        expect(stream, &[235], "AUTH LOGIN").await?;
        return Ok(());
    }
    Err(SendError::refused("smtp server does not support plain or login auth."))
}

fn has_capability(caps: &[String], wanted: &str) -> bool {
    caps.iter().any(|line| line.split_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case(wanted)))
}

fn auth_mechanisms(caps: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for line in caps {
        let upper = line.to_ascii_uppercase();
        let rest = upper.strip_prefix("AUTH ").or_else(|| upper.strip_prefix("AUTH="));
        if let Some(rest) = rest {
            found.extend(rest.split_whitespace().map(str::to_string));
        }
    }
    found
}

async fn send_cmd<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut BufReader<S>, line: &str) -> Result<(), String> {
    let inner = stream.get_mut();
    inner.write_all(line.as_bytes()).await.map_err(|e| format!("smtp write failed: {e}"))?;
    inner.write_all(b"\r\n").await.map_err(|e| format!("smtp write failed: {e}"))?;
    inner.flush().await.map_err(|e| format!("smtp write failed: {e}"))?;
    Ok(())
}

async fn expect<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    wanted: &[u16],
    step: &str,
) -> Result<(u16, Vec<String>), SendError> {
    let (code, lines) = read_reply(stream).await?;
    if !wanted.contains(&code) {
        // 4xx = try later
        let temporary = code / 100 == 4;
        return Err(SendError { why: format!("smtp {step} rejected ({code})."), temporary, wait: None });
    }
    Ok((code, lines))
}

async fn read_reply<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
) -> Result<(u16, Vec<String>), String> {
    let mut lines = Vec::new();
    let mut total = 0usize;
    loop {
        if lines.len() >= MAX_REPLY_LINES {
            return Err("smtp reply too long.".into());
        }
        let mut buf = Vec::new();
        let n = stream.read_until(b'\n', &mut buf).await.map_err(|e| format!("smtp read failed: {e}"))?;
        if n == 0 {
            return Err("smtp closed the connection.".into());
        }
        total += n;
        if total > MAX_REPLY_BYTES {
            return Err("smtp reply too large.".into());
        }
        let text = String::from_utf8_lossy(&buf);
        let line = text.trim_end_matches(['\r', '\n']);
        if line.len() < 3 || !line.as_bytes()[..3].iter().all(u8::is_ascii_digit) {
            return Err("smtp sent an invalid reply.".into());
        }
        let line_code: u16 = line[..3].parse().map_err(|_| "smtp sent an invalid reply.".to_string())?;
        let sep = line.as_bytes().get(3).copied().unwrap_or(b' ');
        let body = line.get(4..).unwrap_or("");
        lines.push(body.to_string());
        if sep == b' ' {
            return Ok((line_code, lines));
        }
        if sep != b'-' {
            return Err("smtp sent an invalid reply.".into());
        }
    }
}

fn format_message(from: &str, to: &str, subject: &str, body: &str) -> Result<String, String> {
    let date = DateTimePrinter::new()
        .timestamp_to_string(&Timestamp::now())
        .map_err(|e| format!("failed to format date: {e}"))?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| format!("failed to generate message id: {e}"))?;
    let id: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let encoded_subject = encode_subject(subject);

    let mut out = format!(
        "From: <{from}>\r\n\
         To: <{to}>\r\n\
         Subject: {encoded_subject}\r\n\
         Date: {date}\r\n\
         Message-ID: <{id}@blups>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n"
    );
    for line in body.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str(".\r\n");
    Ok(out)
}

fn encode_subject(subject: &str) -> String {
    if subject.is_ascii() {
        subject.to_string()
    } else {
        format!("=?UTF-8?B?{}?=", STANDARD.encode(subject.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::rustls::pki_types::pem::PemObject;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

    use super::*;

    // self-signed, tests only
    const CERT: &[u8] = include_bytes!("../../tests/fixtures/smtp/cert.pem");
    const KEY: &[u8] = include_bytes!("../../tests/fixtures/smtp/key.pem");

    fn test_connector() -> Result<TlsConnector, String> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(CERT).unwrap()).unwrap();
        trusting(roots)
    }

    fn test_acceptor() -> TlsAcceptor {
        let (cert, key) = (CertificateDer::from_pem_slice(CERT).unwrap(), PrivateKeyDer::from_pem_slice(KEY).unwrap());
        let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        TlsAcceptor::from(Arc::new(config))
    }

    async fn encrypted_smtp(security: Security) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            if security == Security::StartTls {
                let mut plain = BufReader::new(tcp);
                send_cmd(&mut plain, "220 mock ready").await.unwrap();
                let mut line = String::new();
                for reply in ["250 STARTTLS", "220 go"] {
                    plain.read_line(&mut line).await.unwrap();
                    send_cmd(&mut plain, reply).await.unwrap();
                }
                assert_eq!(line, "EHLO blups\r\nSTARTTLS\r\n");
                tcp = plain.into_inner();
            }
            let Ok(tls) = test_acceptor().accept(tcp).await else { return vec![] };
            let mut stream = BufReader::new(tls);
            if security == Security::Tls {
                send_cmd(&mut stream, "220 mock ready").await.unwrap();
            }
            converse(&mut stream, &["localhost", "AUTH PLAIN"], None).await
        });
        (port, task)
    }

    async fn mock_smtp(
        ehlo_lines: &'static [&'static str],
        auth_reply: Option<&'static str>,
    ) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(tcp);
            send_cmd(&mut stream, "220 mock ready").await.unwrap();
            converse(&mut stream, ehlo_lines, auth_reply).await
        });
        (port, task)
    }

    async fn converse<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut BufReader<S>,
        ehlo_lines: &[&str],
        auth_reply: Option<&str>,
    ) -> Vec<String> {
        let mut seen = Vec::new();
        let mut in_data = false;
        let mut line = String::new();
        loop {
            line.clear();
            if stream.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
            seen.push(trimmed.clone());
            if in_data {
                if trimmed == "." {
                    in_data = false;
                    send_cmd(stream, "250 queued").await.unwrap();
                }
                continue;
            }
            let upper = trimmed.to_ascii_uppercase();
            if upper.starts_with("EHLO") {
                for (i, cap) in ehlo_lines.iter().enumerate() {
                    let sep = if i + 1 == ehlo_lines.len() { ' ' } else { '-' };
                    send_cmd(stream, &format!("250{sep}{cap}")).await.unwrap();
                }
            } else if upper.starts_with("AUTH PLAIN") {
                send_cmd(stream, auth_reply.unwrap_or("235 ok")).await.unwrap();
            } else if upper == "AUTH LOGIN" {
                send_cmd(stream, "334 VXNlcm5hbWU6").await.unwrap();
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                seen.push(line.trim_end_matches(['\r', '\n']).to_string());
                send_cmd(stream, "334 UGFzc3dvcmQ6").await.unwrap();
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                seen.push(line.trim_end_matches(['\r', '\n']).to_string());
                send_cmd(stream, auth_reply.unwrap_or("235 ok")).await.unwrap();
            } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
                send_cmd(stream, "250 ok").await.unwrap();
            } else if upper == "DATA" {
                in_data = true;
                send_cmd(stream, "354 end with .").await.unwrap();
            } else if upper == "QUIT" {
                _ = send_cmd(stream, "221 bye").await;
                break;
            }
        }
        seen
    }

    fn base_config(port: u16, security: Security) -> SmtpConfig {
        SmtpConfig {
            host: "127.0.0.1".into(),
            port,
            security,
            username: None,
            password: None,
            from: "blups@example.com".into(),
            to: "ops@example.com".into(),
        }
    }

    #[tokio::test]
    async fn plain_send_with_dot_stuffing_and_utf8_subject() {
        let (port, server) = mock_smtp(&["localhost"], None).await;
        let subject = "my forum/über 🫙";
        send(&base_config(port, Security::None), subject, "line 1\n.leading\nend").await.unwrap();
        let seen = server.await.unwrap();
        assert!(seen.iter().any(|l| l == "MAIL FROM:<blups@example.com>"));
        assert!(seen.iter().any(|l| l == "RCPT TO:<ops@example.com>"));
        assert!(seen.iter().any(|l| l == &format!("Subject: =?UTF-8?B?{}?=", STANDARD.encode(subject.as_bytes()))));
        assert!(seen.iter().any(|l| l == "..leading"));
    }

    #[tokio::test]
    async fn auth_plain_and_login() {
        let (port, server) = mock_smtp(&["localhost", "AUTH PLAIN LOGIN"], None).await;
        let mut cfg = base_config(port, Security::None);
        cfg.username = Some("user".into());
        cfg.password = Some("s3cr3t".into());
        send(&cfg, "hello", "body").await.unwrap();
        let seen = server.await.unwrap();
        let expected = format!("AUTH PLAIN {}", STANDARD.encode(b"\0user\0s3cr3t"));
        assert!(seen.contains(&expected), "{seen:?}");

        let (port, server) = mock_smtp(&["localhost", "AUTH=LOGIN"], None).await;
        cfg.port = port;
        send(&cfg, "hello", "body").await.unwrap();
        let seen = server.await.unwrap();
        assert!(seen.contains(&"AUTH LOGIN".to_string()));
        assert!(seen.contains(&STANDARD.encode(b"user")));
        assert!(seen.contains(&STANDARD.encode(b"s3cr3t")));
    }

    #[tokio::test]
    async fn starttls_refuses_downgrade_when_missing() {
        let (port, _server) = mock_smtp(&["localhost"], None).await;
        let err = send(&base_config(port, Security::StartTls), "hi", "body").await.unwrap_err().why;
        assert!(err.contains("starttls"), "{err}");
    }

    #[tokio::test]
    async fn rejects_crlf_and_sanitizes_auth_failure() {
        let mut cfg = base_config(25, Security::None);
        cfg.from = "a@b\r\nRCPT TO:<evil@b>".into();
        assert!(send(&cfg, "ok", "body").await.is_err());

        let (port, _server) = mock_smtp(&["localhost", "AUTH PLAIN"], Some("535 bad creds")).await;
        let mut cfg = base_config(port, Security::None);
        cfg.username = Some("user".into());
        cfg.password = Some("super-secret-password".into());
        let err = send(&cfg, "ok", "body").await.unwrap_err().why;
        assert!(err.contains("535"), "{err}");
        assert!(!err.contains("super-secret-password"), "{err}");
    }

    #[tokio::test]
    async fn an_odd_reply_is_an_error_not_a_panic() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            // not utf-8
            tcp.write_all(b"220\xa0mail ready\r\n").await.unwrap();
        });
        assert!(send(&base_config(port, Security::None), "ok", "body").await.is_err());
    }

    #[tokio::test]
    async fn sends_encrypted_and_only_to_a_trusted_server() {
        for security in [Security::Tls, Security::StartTls] {
            let (port, server) = encrypted_smtp(security).await;
            let mut cfg = base_config(port, security);
            (cfg.username, cfg.password) = (Some("user".into()), Some("s3cr3t".into()));
            send_with(test_connector, &cfg, "hello", "gitea is down").await.unwrap();
            let seen = server.await.unwrap();
            assert!(seen.contains(&"gitea is down".to_string()), "{security:?}: {seen:?}");

            let (port, server) = encrypted_smtp(security).await;
            cfg.port = port;
            let err = send(&cfg, "hello", "body").await.unwrap_err().why;
            assert!(err.contains("tls failed"), "{security:?}: {err}");
            assert!(server.await.unwrap().is_empty());
        }
    }

    #[test]
    fn tls_connector_builds() {
        assert!(tls_connector().is_ok());
    }
}

//! Pure-Rust AWS Signature Version 4 (`AWS4-HMAC-SHA256`) signer & XML listing parser
//! for S3-compatible object storage (AWS S3, Cloudflare R2, MinIO, Aliyun OSS, Tencent COS)
//! and WebDAV `PROPFIND` XML responses. Uses workspace `sha2` with zero extra dependencies.
use crate::winhttp_client::parse_and_validate_remote_url;
use chrono::{DateTime, Utc};
use memoweave_desktop::RemoteBackupItem;
use sha2::{Digest, Sha256};

const BLOCK_SIZE: usize = 64;

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_lower(&digest)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// RFC 2104 / FIPS 198-1 HMAC-SHA256 using `sha2::Sha256`.
pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

pub(crate) fn aws_uri_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved || (!encode_slash && b == b'/') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn canonical_query_string(raw_query: &str) -> String {
    if raw_query.is_empty() {
        return String::new();
    }
    let mut pairs: Vec<(String, String)> = raw_query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|part| match part.split_once('=') {
            Some((k, v)) => (aws_uri_encode(&percent_decode(k), true), aws_uri_encode(&percent_decode(v), true)),
            None => (aws_uri_encode(&percent_decode(part), true), String::new()),
        })
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(val) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn host_header(https: bool, host: &str, port: u16) -> String {
    let default_port = if https { 443 } else { 80 };
    let host_fmt = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    if port == default_port {
        host_fmt
    } else {
        format!("{host_fmt}:{port}")
    }
}

/// Returns signed headers `(name, value)` including `x-amz-date`, `x-amz-content-sha256`,
/// and `Authorization: AWS4-HMAC-SHA256 ...`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_s3_request(
    method: &str,
    url: &str,
    region: &str,
    access_key: &str,
    secret_key: &str,
    payload: &[u8],
    extra_headers: &[(&str, &str)],
    now: DateTime<Utc>,
) -> Result<Vec<(String, String)>, String> {
    let parsed = parse_and_validate_remote_url(url)?;
    let eff_region = if region.trim().is_empty() { "us-east-1" } else { region.trim() };
    let (raw_path, raw_query) = match parsed.path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (parsed.path.as_str(), ""),
    };
    let canonical_uri = if raw_path.is_empty() {
        "/".to_owned()
    } else {
        aws_uri_encode(&percent_decode(raw_path), false)
    };
    let canonical_query = canonical_query_string(raw_query);
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();
    let payload_hash = sha256_hex(payload);
    let host_val = host_header(parsed.https, &parsed.host, parsed.port);

    let mut sign_map: Vec<(String, String)> = vec![
        ("host".into(), host_val),
        ("x-amz-content-sha256".into(), payload_hash.clone()),
        ("x-amz-date".into(), amz_date.clone()),
    ];
    for (k, v) in extra_headers {
        let lk = k.trim().to_ascii_lowercase();
        if lk == "authorization" || lk == "host" || lk == "x-amz-date" || lk == "x-amz-content-sha256" {
            continue;
        }
        let collapsed = v.split_whitespace().collect::<Vec<_>>().join(" ");
        sign_map.push((lk, collapsed));
    }
    sign_map.sort_by(|a, b| a.0.cmp(&b.0));

    let canonical_headers: String = sign_map
        .iter()
        .map(|(k, v)| format!("{k}:{v}\n"))
        .collect();
    let signed_headers = sign_map
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        method.to_ascii_uppercase(),
        canonical_uri,
        canonical_query,
        canonical_headers,
        signed_headers,
        payload_hash
    );
    let scope = format!("{date_stamp}/{eff_region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, eff_region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let sig = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={sig}"
    );
    let mut out = Vec::with_capacity(extra_headers.len() + 3);
    for (k, v) in extra_headers {
        if !k.eq_ignore_ascii_case("authorization")
            && !k.eq_ignore_ascii_case("host")
            && !k.eq_ignore_ascii_case("x-amz-date")
            && !k.eq_ignore_ascii_case("x-amz-content-sha256")
        {
            out.push(((*k).to_owned(), (*v).to_owned()));
        }
    }
    out.push(("x-amz-date".into(), amz_date));
    out.push(("x-amz-content-sha256".into(), payload_hash));
    out.push(("Authorization".into(), auth));
    Ok(out)
}

/// Builds the base URL for an S3 bucket (path-style if `bucket` is specified and not already in
/// the host prefix or URL path; virtual-host style passes through unchanged).
pub(crate) fn s3_bucket_base_url(endpoint_url: &str, bucket: Option<&str>) -> Result<String, String> {
    let parsed = parse_and_validate_remote_url(endpoint_url)?;
    let base = endpoint_url.trim().trim_end_matches('/');
    let Some(b) = bucket.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(base.to_owned());
    };
    let host_has_bucket = parsed
        .host
        .to_ascii_lowercase()
        .starts_with(&format!("{}.", b.to_ascii_lowercase()));
    let path_trimmed = parsed.path.trim_matches('/');
    let path_has_bucket = path_trimmed == b || path_trimmed.starts_with(&format!("{b}/"));
    if host_has_bucket || path_has_bucket {
        Ok(base.to_owned())
    } else {
        Ok(format!("{base}/{}", aws_uri_encode(b, true)))
    }
}

pub(crate) fn s3_object_url(
    endpoint_url: &str,
    bucket: Option<&str>,
    key: &str,
) -> Result<String, String> {
    let base = s3_bucket_base_url(endpoint_url, bucket)?;
    let clean_key = key.trim().trim_start_matches('/');
    Ok(format!("{base}/{}", aws_uri_encode(clean_key, false)))
}

pub(crate) fn s3_list_url(
    endpoint_url: &str,
    bucket: Option<&str>,
    prefix: Option<&str>,
) -> Result<String, String> {
    let base = s3_bucket_base_url(endpoint_url, bucket)?;
    let p = prefix.map(|s| s.trim().trim_matches('/')).filter(|s| !s.is_empty());
    match p {
        Some(pr) => Ok(format!("{base}/?list-type=2&prefix={}", aws_uri_encode(&format!("{pr}/"), true))),
        None => Ok(format!("{base}/?list-type=2")),
    }
}

fn decode_xml_entities(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Extracts all inner slices of `<tag>` or `<ns:tag ...>` matching `local_name` (case-insensitive).
fn extract_xml_blocks<'a>(xml: &'a str, local_name: &str) -> Vec<&'a str> {
    let bytes = xml.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel_lt) = xml[i..].find('<') else { break };
        let start_tag = i + rel_lt;
        let Some(rel_gt) = xml[start_tag..].find('>') else { break };
        let end_tag = start_tag + rel_gt;
        let inner_tag = xml[start_tag + 1..end_tag].trim();
        if inner_tag.starts_with('/') || inner_tag.starts_with('?') || inner_tag.starts_with('!') || inner_tag.ends_with('/') {
            i = end_tag + 1;
            continue;
        }
        let full_name = inner_tag.split_whitespace().next().unwrap_or("");
        let local = full_name.rsplit_once(':').map(|(_, l)| l).unwrap_or(full_name);
        if local.eq_ignore_ascii_case(local_name) {
            let content_start = end_tag + 1;
            let mut cursor = content_start;
            let mut found_end = None;
            while let Some(rlt) = xml[cursor..].find("</") {
                let close_start = cursor + rlt;
                let Some(rgt) = xml[close_start..].find('>') else { break };
                let close_name = xml[close_start + 2..close_start + rgt].trim();
                let close_local = close_name.rsplit_once(':').map(|(_, l)| l).unwrap_or(close_name);
                if close_local.eq_ignore_ascii_case(local_name) {
                    found_end = Some((close_start, close_start + rgt + 1));
                    break;
                }
                cursor = close_start + rgt + 1;
            }
            if let Some((c_end, next_i)) = found_end {
                out.push(&xml[content_start..c_end]);
                i = next_i;
                continue;
            }
        }
        i = end_tag + 1;
    }
    out
}

fn first_xml_text(block: &str, local_name: &str) -> Option<String> {
    extract_xml_blocks(block, local_name)
        .into_iter()
        .next()
        .map(|s| decode_xml_entities(s.trim()))
        .filter(|s| !s.is_empty())
}

pub(crate) fn parse_s3_list_objects_xml(xml: &str) -> Vec<RemoteBackupItem> {
    let mut items = Vec::new();
    for block in extract_xml_blocks(xml, "Contents") {
        let Some(key) = first_xml_text(block, "Key") else { continue };
        if !key.to_ascii_lowercase().ends_with(".mwbackup") {
            continue;
        }
        let name = key.rsplit('/').next().unwrap_or(&key).to_owned();
        let size_bytes = first_xml_text(block, "Size")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let modified_at = first_xml_text(block, "LastModified");
        let etag = first_xml_text(block, "ETag").map(|e| e.trim_matches('"').to_owned());
        items.push(RemoteBackupItem {
            name,
            remote_path: key,
            size_bytes,
            modified_at,
            etag,
        });
    }
    sort_remote_items_newest_first(&mut items);
    items
}

pub(crate) fn parse_webdav_propfind_xml(xml: &str, base_path: &str) -> Vec<RemoteBackupItem> {
    let base_norm = base_path.trim_end_matches('/');
    let mut items = Vec::new();
    for block in extract_xml_blocks(xml, "response") {
        let Some(href_raw) = first_xml_text(block, "href") else { continue };
        let href = percent_decode(href_raw.trim());
        let path_only = if let Some(rest) = href
            .strip_prefix("https://")
            .or_else(|| href.strip_prefix("http://"))
        {
            match rest.find('/') {
                Some(i) => &rest[i..],
                None => "/",
            }
        } else {
            href.as_str()
        };
        let trimmed = path_only.trim_end_matches('/');
        if !trimmed.to_ascii_lowercase().ends_with(".mwbackup") {
            continue;
        }
        let name = trimmed.rsplit('/').next().unwrap_or(trimmed).to_owned();
        let rel = if !base_norm.is_empty() && trimmed.starts_with(base_norm) {
            trimmed[base_norm.len()..].trim_start_matches('/').to_owned()
        } else {
            trimmed.trim_start_matches('/').to_owned()
        };
        let size_bytes = first_xml_text(block, "getcontentlength")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let modified_at = first_xml_text(block, "getlastmodified");
        let etag = first_xml_text(block, "getetag").map(|e| e.trim_matches('"').to_owned());
        items.push(RemoteBackupItem {
            name,
            remote_path: if rel.is_empty() { trimmed.to_owned() } else { rel },
            size_bytes,
            modified_at,
            etag,
        });
    }
    sort_remote_items_newest_first(&mut items);
    items
}

fn parse_sort_ts(raw: Option<&str>) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return i64::MIN;
    };
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return dt.timestamp_millis();
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(s) {
        return dt.timestamp_millis();
    }
    i64::MIN
}

fn sort_remote_items_newest_first(items: &mut [RemoteBackupItem]) {
    items.sort_by(|a, b| {
        parse_sort_ts(b.modified_at.as_deref())
            .cmp(&parse_sort_ts(a.modified_at.as_deref()))
            .then_with(|| b.name.cmp(&a.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn rfc4231_hmac_sha256_vector_matches() {
        let key = [0x0bu8; 20];
        let mac = hmac_sha256(&key, b"Hi There");
        assert_eq!(
            hex_lower(&mac),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn aws_s3_sigv4_official_get_test_vector_matches_byte_for_byte() {
        // Official AWS S3 SigV4 docs: Example GET Object
        let now = Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap();
        let headers = sign_s3_request(
            "GET",
            "https://examplebucket.s3.amazonaws.com/test.txt",
            "us-east-1",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            b"",
            &[("Range", "bytes=0-9")],
            now,
        )
        .unwrap();
        let auth = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn aws_s3_sigv4_list_objects_v2_and_xml_parsers_work() {
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        let url = s3_list_url("https://s3.us-west-2.amazonaws.com", Some("mw-bkt"), Some("daily")).unwrap();
        assert_eq!(url, "https://s3.us-west-2.amazonaws.com/mw-bkt/?list-type=2&prefix=daily%2F");
        let vhost = s3_bucket_base_url("https://mw-bkt.s3.us-west-2.amazonaws.com/", Some("mw-bkt")).unwrap();
        assert_eq!(vhost, "https://mw-bkt.s3.us-west-2.amazonaws.com");
        let hdrs = sign_s3_request("GET", &url, "us-west-2", "AKID", "SECRET", b"", &[], now).unwrap();
        let auth = hdrs.iter().find(|(k, _)| k == "Authorization").unwrap().1.as_str();
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKID/20261219/us-west-2/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="));

        let s3_xml = r#"<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
            <Contents><Key>daily/old.mwbackup</Key><LastModified>2026-12-18T08:00:00Z</LastModified><ETag>&quot;e1&quot;</ETag><Size>1200</Size></Contents>
            <Contents><Key>daily/ignore.txt</Key><LastModified>2026-12-19T10:00:00Z</LastModified><Size>10</Size></Contents>
            <Contents><Key>daily/new.mwbackup</Key><LastModified>2026-12-19T09:00:00Z</LastModified><ETag>"e2"</ETag><Size>2400</Size></Contents>
        </ListBucketResult>"#;
        let s3_items = parse_s3_list_objects_xml(s3_xml);
        assert_eq!(s3_items.len(), 2);
        assert_eq!(s3_items[0].name, "new.mwbackup");
        assert_eq!(s3_items[0].etag.as_deref(), Some("e2"));
        assert_eq!(s3_items[1].name, "old.mwbackup");
        assert_eq!(s3_items[1].etag.as_deref(), Some("e1"));

        let dav_xml = r#"<d:multistatus xmlns:d="DAV:">
            <d:response><d:href>/dav/backups/</d:href><d:propstat><d:prop/></d:propstat></d:response>
            <d:response><d:href>/dav/backups/a.mwbackup</d:href><d:propstat><d:prop><d:getcontentlength>512</d:getcontentlength><d:getlastmodified>Fri, 18 Dec 2026 10:00:00 GMT</d:getlastmodified><d:getetag>"t1"</d:getetag></d:prop></d:propstat></d:response>
            <d:response><d:href>/dav/backups/b.mwbackup</d:href><d:propstat><d:prop><d:getcontentlength>900</d:getcontentlength><d:getlastmodified>Sat, 19 Dec 2026 10:00:00 GMT</d:getlastmodified><d:getetag>"t2"</d:getetag></d:prop></d:propstat></d:response>
        </d:multistatus>"#;
        let dav_items = parse_webdav_propfind_xml(dav_xml, "/dav");
        assert_eq!(dav_items.len(), 2);
        assert_eq!(dav_items[0].name, "b.mwbackup");
        assert_eq!(dav_items[0].remote_path, "backups/b.mwbackup");
        assert_eq!(dav_items[1].size_bytes, 512);
    }
}

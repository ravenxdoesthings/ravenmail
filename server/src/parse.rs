use crate::store::Summary;
use anyhow::{Context, Result};
use mail_parser::MessageParser;

/// Build a list entry from raw header bytes.
pub fn parse_summary(uid: u32, seen: bool, header: &[u8]) -> Summary {
    let msg = MessageParser::default().parse(header);
    let from = msg
        .as_ref()
        .and_then(|m| m.from())
        .and_then(|a| a.first())
        .map(|a| match (a.name(), a.address()) {
            (Some(n), Some(addr)) => format!("{n} <{addr}>"),
            (None, Some(addr)) => addr.to_string(),
            (Some(n), None) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    Summary {
        uid,
        subject: msg.as_ref().and_then(|m| m.subject()).unwrap_or("(no subject)").to_string(),
        from,
        date: msg.as_ref().and_then(|m| m.date()).map(|d| d.to_timestamp()).unwrap_or(0),
        seen,
    }
}

/// Extract (text, html) bodies from a full RFC 5322 message.
pub fn parse_body(raw: &[u8]) -> Result<(Option<String>, Option<String>)> {
    let msg = MessageParser::default().parse(raw).context("unparseable message")?;
    Ok((msg.body_text(0).map(|c| c.to_string()), msg.body_html(0).map(|c| c.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADERS: &[u8] = b"From: Alice Example <alice@example.com>\r\n\
        Subject: Hello there\r\n\
        Date: Tue, 1 Dec 2026 10:00:00 +0000\r\n\r\n";

    #[test]
    fn summary_extracts_name_address_subject_date() {
        let s = parse_summary(7, false, HEADERS);
        assert_eq!(s.uid, 7);
        assert_eq!(s.from, "Alice Example <alice@example.com>");
        assert_eq!(s.subject, "Hello there");
        assert_eq!(s.date, 1796119200);
        assert!(!s.seen);
    }

    #[test]
    fn summary_keeps_seen_flag() {
        assert!(parse_summary(1, true, HEADERS).seen);
    }

    #[test]
    fn summary_decodes_rfc2047_subject() {
        let h = b"From: bob@example.com\r\nSubject: =?UTF-8?B?R3LDvMOfZSBhdXMgS8O2bG4=?=\r\n\r\n";
        assert_eq!(parse_summary(1, false, h).subject, "Grüße aus Köln");
    }

    #[test]
    fn summary_bare_address_has_no_brackets() {
        let h = b"From: bob@example.com\r\nSubject: x\r\n\r\n";
        assert_eq!(parse_summary(1, false, h).from, "bob@example.com");
    }

    #[test]
    fn summary_missing_fields_get_defaults() {
        let s = parse_summary(3, false, b"X-Other: 1\r\n\r\n");
        assert_eq!(s.subject, "(no subject)");
        assert_eq!(s.from, "");
        assert_eq!(s.date, 0);
    }

    #[test]
    fn summary_survives_garbage() {
        let s = parse_summary(4, false, &[0xff, 0xfe, 0x00, b'\n']);
        assert_eq!(s.uid, 4);
    }

    #[test]
    fn body_multipart_alternative_yields_both_parts() {
        let raw = b"From: a@example.com\r\nSubject: s\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/alternative; boundary=XX\r\n\r\n\
            --XX\r\nContent-Type: text/plain\r\n\r\nplain part\r\n\
            --XX\r\nContent-Type: text/html\r\n\r\n<p>html <b>part</b></p>\r\n\
            --XX--\r\n";
        let (text, html) = parse_body(raw).unwrap();
        assert_eq!(text.as_deref().map(str::trim), Some("plain part"));
        assert!(html.unwrap().contains("<b>part</b>"));
    }

    #[test]
    fn body_html_only_message_has_html() {
        let raw = b"From: a@example.com\r\nContent-Type: text/html\r\n\r\n<h1>Hi</h1>";
        let (_, html) = parse_body(raw).unwrap();
        assert!(html.unwrap().contains("<h1>Hi</h1>"));
    }

    #[test]
    fn body_decodes_quoted_printable() {
        let raw = b"From: a@example.com\r\nContent-Type: text/plain; charset=utf-8\r\n\
            Content-Transfer-Encoding: quoted-printable\r\n\r\ncaf=C3=A9";
        let (text, _) = parse_body(raw).unwrap();
        assert_eq!(text.as_deref().map(str::trim), Some("café"));
    }
}

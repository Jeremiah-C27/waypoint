//! Small, dependency-free PDF writer for client facing reports.

pub(super) fn render(
    brand: &str,
    client: &str,
    site: &str,
    sections: &[(String, Vec<String>)],
    map: Vec<String>,
) -> Vec<u8> {
    let mut pages: Vec<Vec<String>> = vec![Vec::new()];
    let mut y = 742i32;
    let new_page = |pages: &mut Vec<Vec<String>>, y: &mut i32| {
        pages.push(Vec::new());
        *y = 742;
    };
    let put = |pages: &mut Vec<Vec<String>>, y: &mut i32, text: String, size: i32, bold: bool| {
        if *y < 82 {
            new_page(pages, y);
        }
        let safe = escape(&text);
        pages.last_mut().unwrap().push(format!(
            "BT /{} {} Tf 48 {} Td ({}) Tj ET",
            if bold { "F2" } else { "F1" },
            size,
            *y,
            safe
        ));
        *y -= size + 9;
    };
    for line in wrap(brand, 27) {
        put(&mut pages, &mut y, line, 20, true);
    }
    put(&mut pages, &mut y, "CLIENT REPORT".into(), 10, true);
    for line in wrap(client, 36) {
        put(&mut pages, &mut y, line, 15, true);
    }
    for line in wrap(site, 49) {
        put(&mut pages, &mut y, line, 11, false);
    }
    y -= 10;
    for (heading, lines) in sections {
        if y < 110 {
            new_page(&mut pages, &mut y);
        }
        put(&mut pages, &mut y, heading.clone(), 14, true);
        for line in lines {
            for wrapped in wrap(line, 54) {
                put(&mut pages, &mut y, wrapped, 10, false);
            }
        }
        y -= 8;
    }
    if !map.is_empty() {
        pages.push(map);
    }
    let count = pages.len();
    for (i, page) in pages.iter_mut().enumerate() {
        page.push(format!(
            "BT /F1 8 Tf 48 38 Td ({}) Tj ET",
            escape(&format!(
                "{}  |  {}  |  Page {} of {}",
                brand.chars().take(22).collect::<String>(),
                client.chars().take(24).collect::<String>(),
                i + 1,
                count
            ))
        ));
    }
    build_pdf(&pages)
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if matches!(c, '·' | '—' | '–') {
                '-'
            } else if matches!(c, '\t' | '\r' | '\n') {
                ' '
            } else if c.is_ascii_graphic() || c == ' ' || winansi(c).is_some() {
                c
            } else {
                '?'
            }
        })
        .collect()
}
pub(super) fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in clean(s).chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if c.is_ascii() => out.push(c),
            c => {
                if let Some(byte) = winansi(c) {
                    out.push_str(&format!("\\{:03o}", byte));
                } else {
                    out.push('?');
                }
            }
        }
    }
    out
}
fn winansi(c: char) -> Option<u8> {
    let n = c as u32;
    if (0xA0..=0xFF).contains(&n) {
        return Some(n as u8);
    }
    Some(match c {
        '€' => 0x80,
        '‚' => 0x82,
        'ƒ' => 0x83,
        '„' => 0x84,
        '…' => 0x85,
        '†' => 0x86,
        '‡' => 0x87,
        'ˆ' => 0x88,
        '‰' => 0x89,
        'Š' => 0x8A,
        '‹' => 0x8B,
        'Œ' => 0x8C,
        'Ž' => 0x8E,
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '•' => 0x95,
        '–' => 0x96,
        '—' => 0x97,
        '˜' => 0x98,
        '™' => 0x99,
        'š' => 0x9A,
        '›' => 0x9B,
        'œ' => 0x9C,
        'ž' => 0x9E,
        'Ÿ' => 0x9F,
        _ => return None,
    })
}
fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in clean(s).split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        for c in word.chars() {
            if !line.is_empty() && line.chars().count() >= width {
                out.push(std::mem::take(&mut line));
            }
            line.push(c);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}
fn build_pdf(pages: &[Vec<String>]) -> Vec<u8> {
    let n = pages.len();
    let mut objs = vec![String::new(); 4 + n * 2];
    objs[0] = "<< /Type /Catalog /Pages 2 0 R >>".into();
    objs[2] =
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into();
    objs[3] =
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .into();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 5 + i * 2)).collect();
    objs[1] = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), n);
    for (i, page) in pages.iter().enumerate() {
        let p = 4 + i * 2;
        let c = p + 1;
        let stream = page.join("\n");
        objs[p] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
            c + 1
        );
        objs[c] = format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            stream.len(),
            stream
        );
    }
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0usize];
    for (i, obj) in objs.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, obj).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for off in offsets.iter().skip(1) {
        pdf.extend_from_slice(format!("{:010} 00000 n \n", off).as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            offsets.len(),
            xref
        )
        .as_bytes(),
    );
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_offsets_and_multiple_pages() {
        let sections = vec![("Findings".into(), vec!["A finding".repeat(220)])];
        let pdf = render("Brand", "Client", "Site", &sections, vec![]);
        let s = String::from_utf8(pdf).unwrap();
        assert!(s.contains("/Count 2"));
        let start: usize = s
            .split("startxref\n")
            .nth(1)
            .unwrap()
            .split('\n')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(&s[start..start + 4], "xref");
    }
    #[test]
    fn escapes_and_sanitizes_malformed_text() {
        let pdf = render(
            "A(B)\\\n",
            "Client",
            "Site",
            &[("H".into(), vec!["bad\u{fffd}(x)".into()])],
            vec![],
        );
        let s = String::from_utf8(pdf).unwrap();
        assert!(s.contains("A\\(B\\)\\\\ "));
        assert!(s.contains("bad?\\(x\\)"));
        assert!(!s.contains('\u{fffd}'));
    }
    #[test]
    fn preserves_common_latin_client_names_in_winansi() {
        let encoded = escape("José Müller — €");
        assert_eq!(encoded, "Jos\\351 M\\374ller - \\200");
        let lines = wrap("Müller-Søren", 5);
        assert!(lines.iter().all(|line| line.chars().count() <= 5));
        assert!(lines.concat() == "Müller-Søren");
    }
}

//! The look of every BiGit email: a logo header, one card, and a footer that says why the
//! mail was sent. Tables and inline styles only, because mail programs ignore most CSS.
//!
//! Nothing is loaded from the network (the logo is embedded in the message), there are no
//! tracking links, and the address behind the button is also written out, so a reader can
//! check where it leads. Every value is escaped here.
use crate::{MailError, notification::host, origin};
use lettre::message::{Attachment, MultiPart, SinglePart, header::ContentType};

const LOGO: &[u8] = include_bytes!("../assets/logo.png");
const LOGO_ID: &str = "logo@bigit";

/// A labelled value, optionally a link.
pub(crate) struct Row {
    pub label: &'static str,
    pub value: String,
    pub url: Option<String>,
}

impl Row {
    pub(crate) fn new(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
            url: None,
        }
    }
    pub(crate) fn link(label: &'static str, value: impl Into<String>, url: String) -> Self {
        Self {
            label,
            value: value.into(),
            url: Some(url),
        }
    }
}

/// The colour of the line above the card.
#[derive(Clone, Copy, Default)]
pub(crate) enum Tone {
    #[default]
    Neutral,
    Good,
    Bad,
}

/// One email. Empty parts are left out.
#[derive(Default)]
pub(crate) struct Page {
    pub tone: Tone,
    pub heading: String,
    pub greeting: Option<String>,
    pub intro: Vec<String>,
    pub rows: Vec<Row>,
    /// Text somebody wrote, shown as a quotation with its line breaks.
    pub quote: Option<String>,
    /// Button label and address.
    pub button: Option<(String, String)>,
    /// Write the button's address out below it (links that carry a one-time code).
    pub show_address: bool,
    /// After the button.
    pub outro: Vec<String>,
    /// Why this email was sent.
    pub footer: String,
    /// Whether the footer links to the notification settings.
    pub settings: bool,
}

pub(crate) fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const FONT: &str =
    "font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif";

impl Page {
    pub(crate) fn html(&self) -> String {
        let host = escape(&host());
        let heading = escape(&self.heading);
        let preview = escape(self.intro.first().map_or("", String::as_str));
        let accent = match self.tone {
            Tone::Neutral => "#4f39f6",
            Tone::Good => "#008236",
            Tone::Bad => "#c10007",
        };
        let mut card = format!(
            "<h1 class=\"ink\" style=\"margin:0 0 16px;font-size:20px;line-height:28px;font-weight:600;color:#18181b\">{heading}</h1>\n"
        );
        let paragraph = |text: &str| {
            format!(
                "<p class=\"ink\" style=\"margin:0 0 16px;font-size:15px;line-height:24px;color:#27272a\">{}</p>\n",
                escape(text)
            )
        };
        if let Some(name) = &self.greeting {
            card.push_str(&paragraph(&format!("Hello {name},")));
        }
        for text in &self.intro {
            card.push_str(&paragraph(text));
        }
        if !self.rows.is_empty() {
            card.push_str("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"margin:0 0 20px\">\n");
            for row in &self.rows {
                let value = match &row.url {
                    Some(url) => format!(
                        "<a class=\"link\" href=\"{}\" style=\"color:#4f39f6\">{}</a>",
                        escape(url),
                        escape(&row.value)
                    ),
                    None => escape(&row.value),
                };
                card.push_str(&format!(
                    "<tr><td class=\"muted\" valign=\"top\" width=\"130\" style=\"padding:4px 12px 4px 0;font-size:14px;line-height:20px;color:#52525b\">{}</td>\
                     <td class=\"ink\" valign=\"top\" style=\"padding:4px 0;font-size:14px;line-height:20px;color:#18181b;word-break:break-word\">{value}</td></tr>\n",
                    escape(row.label)
                ));
            }
            card.push_str("</table>\n");
        }
        if let Some(quote) = &self.quote {
            card.push_str(&format!(
                "<div class=\"ink line\" style=\"margin:0 0 20px;padding:4px 0 4px 16px;border-left:3px solid #e4e4e7;font-size:15px;line-height:24px;color:#27272a;word-break:break-word\">{}</div>\n",
                escape(quote).replace('\n', "<br>\n")
            ));
        }
        if let Some((label, url)) = &self.button {
            let url = escape(url);
            card.push_str(&format!(
                "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" style=\"margin:4px 0 20px\"><tr>\
                 <td bgcolor=\"#4f39f6\" style=\"border-radius:8px\"><a href=\"{url}\" style=\"display:inline-block;padding:10px 20px;font-size:15px;line-height:20px;font-weight:600;color:#ffffff;text-decoration:none\">{}</a></td>\
                 </tr></table>\n",
                escape(label)
            ));
            if self.show_address {
                card.push_str(&format!(
                    "<p class=\"muted\" style=\"margin:0 0 16px;font-size:13px;line-height:20px;color:#52525b\">Or open this address in your browser:<br>\
                     <a class=\"link\" href=\"{url}\" style=\"color:#4f39f6;word-break:break-all\">{url}</a></p>\n"
                ));
            }
        }
        for text in &self.outro {
            card.push_str(&paragraph(text));
        }
        let settings = if self.settings {
            format!(
                " <a class=\"muted\" href=\"{}/-/profile/notifications\" style=\"color:#52525b\">Notification settings</a>",
                escape(&origin())
            )
        } else {
            String::new()
        };
        format!(
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
             <meta name=\"color-scheme\" content=\"light dark\">\n\
             <title>{heading}</title>\n\
             <style>\n@media (prefers-color-scheme:dark){{\
             .page{{background:#09090b!important}}.card{{background:#18181b!important;border-left-color:#3f3f46!important;border-right-color:#3f3f46!important;border-bottom-color:#3f3f46!important}}\
             .ink{{color:#fafafa!important}}.muted{{color:#a1a1aa!important}}.link{{color:#a3b3ff!important}}\
             .line{{border-color:#3f3f46!important}}}}\n</style>\n</head>\n\
             <body class=\"page\" style=\"margin:0;padding:0;background:#fafafa\">\n\
             <div style=\"display:none;max-height:0;overflow:hidden\">{preview}</div>\n\
             <table class=\"page\" role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" bgcolor=\"#fafafa\" style=\"{FONT}\"><tr>\
             <td align=\"center\" style=\"padding:32px 16px\">\n\
             <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"max-width:600px\" align=\"center\">\n\
             <tr><td align=\"left\" style=\"padding:0 0 20px\"><table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\"><tr>\
             <td><img src=\"cid:{LOGO_ID}\" width=\"32\" height=\"32\" alt=\"\" style=\"display:block;border:0;border-radius:8px\"></td>\
             <td class=\"ink\" style=\"padding-left:10px;font-size:18px;font-weight:700;color:#18181b\">BiGit</td>\
             </tr></table></td></tr>\n\
             <tr><td class=\"card\" align=\"left\" bgcolor=\"#ffffff\" style=\"padding:28px 28px 12px;background:#ffffff;border:1px solid #e4e4e7;border-top:3px solid {accent};border-radius:12px\">\n\
             {card}</td></tr>\n\
             <tr><td class=\"muted\" align=\"left\" style=\"padding:20px 4px 0;font-size:12px;line-height:18px;color:#52525b\">\
             {}{settings}<br>Sent by BiGit on {host}</td></tr>\n\
             </table>\n</td></tr></table>\n</body>\n</html>\n",
            escape(&self.footer)
        )
    }

    /// The same content as plain text.
    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        let mut block = |text: &str| {
            out.push_str(text);
            out.push_str("\n\n");
        };
        if let Some(name) = &self.greeting {
            block(&format!("Hello {name},"));
        }
        for text in &self.intro {
            block(text);
        }
        if let Some((label, url)) = &self.button {
            block(&format!("{label}:\n{url}"));
        }
        for text in &self.outro {
            block(text);
        }
        out.push_str(&format!(
            "-- \n{}\nSent by BiGit on {}\n",
            self.footer,
            host()
        ));
        out
    }

    /// The message body: `text`, and the HTML page with its embedded logo.
    pub(crate) fn body(&self, text: String) -> Result<MultiPart, MailError> {
        let png = ContentType::parse("image/png").map_err(|_| MailError::Configuration)?;
        Ok(MultiPart::alternative()
            .singlepart(SinglePart::plain(text))
            .multipart(
                MultiPart::related()
                    .singlepart(SinglePart::html(self.html()))
                    .singlepart(
                        Attachment::new_inline(LOGO_ID.to_owned()).body(LOGO.to_vec(), png),
                    ),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_escape_values_and_load_nothing_remote() {
        let page = Page {
            heading: "A <b>".into(),
            greeting: Some("<script>x</script>".into()),
            intro: vec!["1 & 2".into()],
            rows: vec![Row::link(
                "Project",
                "\"p\"",
                "https://x.test/?a=1&b=\"".into(),
            )],
            quote: Some("one\n<img src=x>".into()),
            button: Some(("Open".into(), "https://x.test/go".into())),
            show_address: true,
            outro: vec!["Bye".into()],
            footer: "Because <i>".into(),
            settings: true,
            ..Page::default()
        };
        let html = page.html();
        for bad in ["<script>", "<b>", "<i>", "<img src=x>"] {
            assert!(!html.contains(bad), "{bad}");
        }
        assert!(html.contains("one<br>\n&lt;img"));
        assert!(html.contains("href=\"https://x.test/?a=1&amp;b=&quot;\""));
        // The only image is the embedded logo.
        assert_eq!(html.matches("src=").count(), 2, "logo and escaped text");
        assert!(html.contains("src=\"cid:logo@bigit\""));
        assert_eq!(html.matches("https://x.test/go").count(), 3);
        assert!(page.text().contains("Open:\nhttps://x.test/go\n"));
        assert!(LOGO.starts_with(b"\x89PNG") && LOGO.len() < 10_000);
    }
}

//! A receipt for a market deal: what the buyer and seller agreed, made from
//! the deal both of them signed. Both sides can see it in the app and save
//! it as a page they can print or keep.
//!
//! It records an agreement between two users. Treeline isn't a party to the
//! sale and doesn't handle or confirm payment, and the receipt says so.

use serde_json::{Value, json};

use crate::deals::{DealRec, DealStatus};

/// Everything a receipt shows, worked out once.
pub struct Receipt {
    /// Short number people can read out: the start of the deal's id.
    pub number: String,
    /// The deal's full id (what both signatures cover).
    pub fingerprint: String,
    pub title: String,
    pub app: Option<String>,
    pub price: Option<String>,
    pub terms: String,
    pub coin: Option<String>,
    pub seller_name: Option<String>,
    pub seller_id: String,
    pub buyer_name: Option<String>,
    pub buyer_id: String,
    pub offered: String,
    pub agreed: String,
    /// Both signatures and the terms check out.
    pub verified: bool,
    /// You're the buyer.
    pub buying: bool,
}

impl Receipt {
    /// The receipt for an agreed deal (None for any other).
    /// `other_name`: what you know the other person by.
    pub fn of(d: &DealRec, other_name: Option<String>, utc_offset_s: i64) -> Option<Receipt> {
        let deal = d.deal.as_ref().filter(|_| d.status == DealStatus::Agreed)?;
        let id = hex::encode(d.id());
        let verified = deal.verify().is_ok() && deal.offer.id() == d.id() && d.offer.is_for_terms(&d.terms, &d.salt);
        let me_name = d.receipt.my_name.clone().filter(|n| !n.is_empty());
        let other_name = other_name.filter(|n| !n.is_empty());
        let (seller_name, buyer_name) = if d.buying { (other_name, me_name) } else { (me_name, other_name) };
        let short = |k: &[u8]| hex::encode(&k[..8]);
        Some(Receipt {
            number: id[..12].to_uppercase().as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("-"),
            fingerprint: id,
            title: d.title.clone(),
            app: d.app.as_ref().map(|a| format!("{} {}", a.package, a.version_name).trim().to_string()),
            price: d.receipt.price.clone(),
            terms: d.terms.clone(),
            coin: d.receipt.coin.clone(),
            seller_name,
            seller_id: short(&deal.seller_id()),
            buyer_name,
            buyer_id: short(&deal.buyer()),
            offered: when(deal.offer.at, utc_offset_s),
            agreed: when(deal.accepted_at, utc_offset_s),
            verified,
            buying: d.buying,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "number": self.number,
            "fingerprint": self.fingerprint,
            "title": self.title,
            "app": self.app,
            "price": self.price,
            "terms": self.terms,
            "coin": self.coin,
            "seller_name": self.seller_name,
            "seller_id": self.seller_id,
            "buyer_name": self.buyer_name,
            "buyer_id": self.buyer_id,
            "offered": self.offered,
            "agreed": self.agreed,
            "verified": self.verified,
            "buying": self.buying,
            "payment": PAYMENT,
            "notice": NOTICE,
        })
    }

    /// A standalone page (no scripts, nothing fetched) to save or print.
    pub fn to_html(&self) -> String {
        let e = escape;
        let person = |name: &Option<String>, id: &str| match name {
            Some(n) => format!("{}<br><span class=\"id\">ID {}</span>", e(n), e(id)),
            None => format!("<span class=\"id\">ID {}</span>", e(id)),
        };
        let row = |k: &str, v: String| format!("<tr><th>{k}</th><td>{v}</td></tr>\n");
        let mut rows = String::new();
        rows += &row("Item", e(&self.title));
        if let Some(a) = &self.app {
            rows += &row("App", format!("<span class=\"id\">{}</span>", e(a)));
        }
        if let Some(p) = &self.price {
            rows += &row("Asking price", e(p));
        }
        rows += &row("Agreed terms", format!("“{}”<br><span class=\"small\">In the buyer's words, as sent with the offer.</span>", e(&self.terms)));
        let pay = match &self.coin {
            Some(c) => format!("{PAYMENT} The seller's listing accepted {}.", e(c)),
            None => PAYMENT.to_string(),
        };
        rows += &row("Payment", pay);
        rows += &row("Seller", person(&self.seller_name, &self.seller_id));
        rows += &row("Buyer", person(&self.buyer_name, &self.buyer_id));
        rows += &row("Offer made", e(&self.offered));
        rows += &row("Agreed", e(&self.agreed));
        let check = if self.verified {
            "<p class=\"ok\">✓ Signed by both: the buyer signed the offer and the seller signed their acceptance. Treeline checked both signatures when this receipt was made.</p>"
        } else {
            "<p class=\"bad\">✗ The signatures on this deal didn't check out. Don't rely on this receipt.</p>"
        };
        format!(
            r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Treeline receipt {number}</title>
<style>
body{{margin:0;background:#F6F1E7;color:#10202F;font:16px/1.55 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}}
main{{max-width:640px;margin:32px auto;background:#fff;border:1px solid #D9CFBF;border-radius:16px;padding:32px}}
h1{{font:800 28px/1.15 Georgia,serif;margin:0 0 4px}}
.sub{{color:#3A4A5A;margin:0 0 20px}}
.num{{font:600 15px ui-monospace,monospace;letter-spacing:.04em}}
table{{width:100%;border-collapse:collapse;margin:8px 0 16px}}
th{{text-align:left;vertical-align:top;width:34%;padding:10px 12px 10px 0;color:#3A4A5A;font-weight:600;border-top:1px solid #EFE7D8}}
td{{padding:10px 0;border-top:1px solid #EFE7D8;overflow-wrap:anywhere}}
.id{{font:13px ui-monospace,monospace;color:#3A4A5A}}
.small{{font-size:13px;color:#3A4A5A}}
.ok{{background:#E7F3EC;border-radius:10px;padding:12px 14px;margin:0 0 16px}}
.bad{{background:#FBE9E7;border-radius:10px;padding:12px 14px;margin:0 0 16px;color:#8C1C14}}
.fp{{font:12px ui-monospace,monospace;color:#3A4A5A;overflow-wrap:anywhere}}
.notice{{font-size:13px;color:#3A4A5A;border-top:1px solid #D9CFBF;padding-top:14px;margin-top:16px}}
@media print{{body{{background:#fff}}main{{border:0;margin:0;max-width:none}}}}
</style>
</head>
<body>
<main>
<h1>Receipt</h1>
<p class="sub">A sale agreed between two people in Treeline Market · No. <span class="num">{number}</span></p>
{check}
<table>
{rows}</table>
<p class="fp">Deal fingerprint: {fingerprint}</p>
<p class="notice">{notice}</p>
</main>
</body>
</html>
"#,
            number = e(&self.number),
            check = check,
            rows = rows,
            fingerprint = e(&self.fingerprint),
            notice = NOTICE,
        )
    }
}

pub const PAYMENT: &str = "Arranged directly between the buyer and the seller. Treeline doesn't handle payment and can't confirm it was made.";

pub const NOTICE: &str = "This receipt records what the buyer and the seller agreed in Treeline. Treeline and its maker are not a party to the sale, did not handle payment, and don't guarantee the item, the seller or the buyer. As both agreed, all sales are final between the buyer and the seller. This is not a tax invoice. Nothing here limits any right you have under the law.";

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "November 23, 2026 at 10:52 p.m." in the device's time zone.
pub fn when(secs: u64, utc_offset_s: i64) -> String {
    let t = (secs as i64 + utc_offset_s).max(0) as u64;
    let (y, m, d) = crate::recordings::civil(t / 86_400);
    let mins = t % 86_400 / 60;
    let (h, mi) = (mins / 60, mins % 60);
    let (h12, ampm) = match h {
        0 => (12, "a.m."),
        1..=11 => (h, "a.m."),
        12 => (12, "p.m."),
        _ => (h - 12, "p.m."),
    };
    format!("{} {d}, {y} at {h12}:{mi:02} {ampm}", MONTHS[(m - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_naturally() {
        // 2026-11-24 06:52 UTC is 10:52 p.m. on the 23rd in Vancouver (UTC-8).
        assert_eq!(when(1_795_503_120, -8 * 3600), "November 23, 2026 at 10:52 p.m.");
        assert_eq!(when(0, 0), "January 1, 1970 at 12:00 a.m.");
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(escape("<b>\"x\" & 'y'</b>"), "&lt;b&gt;&quot;x&quot; &amp; &#39;y&#39;&lt;/b&gt;");
    }
}

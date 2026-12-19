//! The only place feeds are named. A feed is one URL and how to read it;
//! adding or removing one is a row here (plus a [`FeedFormat`] arm for a new
//! format). URLs never come from the wire.

/// How a feed's body is read (`parse`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedFormat {
    /// `#` / `;` comments, one IP address or CIDR per line.
    IpText,
    /// Spamhaus DROP: one JSON object per line with a `cidr` string, and a
    /// `{"type":"metadata"}` footer.
    DropNdjson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedDef {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub format: FeedFormat,
    /// Shown next to the URL before the user enables the feature.
    pub terms: &'static str,
}

pub const FEEDS: &[FeedDef] = &[
    FeedDef {
        id: "feodo-ipblocklist",
        name: "abuse.ch Feodo Tracker",
        url: "https://feodotracker.abuse.ch/downloads/ipblocklist_recommended.txt",
        format: FeedFormat::IpText,
        terms: "Botnet command-and-control IPs. CC0 (https://abuse.ch/terms-of-use/).",
    },
    FeedDef {
        id: "spamhaus-drop-v4",
        name: "Spamhaus DROP (IPv4)",
        url: "https://www.spamhaus.org/drop/drop_v4.json",
        format: FeedFormat::DropNdjson,
        terms: "Hijacked or criminal netblocks. Free of charge; terms at https://www.spamhaus.org/drop/terms/.",
    },
    FeedDef {
        id: "spamhaus-drop-v6",
        name: "Spamhaus DROP (IPv6)",
        url: "https://www.spamhaus.org/drop/drop_v6.json",
        format: FeedFormat::DropNdjson,
        terms: "Hijacked or criminal netblocks. Free of charge; terms at https://www.spamhaus.org/drop/terms/.",
    },
];

/// The feed with this id.
pub fn find(id: &str) -> Option<(usize, &'static FeedDef)> {
    FEEDS.iter().enumerate().find(|(_, feed)| feed.id == id)
}

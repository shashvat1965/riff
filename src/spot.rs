//! Spotify's own endpoints for what the public Web API can't do: radio,
//! folders, collaborator invites, Blend and Jam invites, "Exclude from your
//! taste profile", "Don't play this artist", playlist covers. They are the
//! calls Spotify's web player makes (read from its scripts), sent with the
//! login5 token from the playback login, like social.rs.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::social::Social;

const SP: &str = "https://spclient.wg.spotify.com";

/// A folder in Your Library. Spotify keeps folders as marker entries in the
/// user's "rootlist" (the ordered list of their playlists):
/// `spotify:start-group:<hash>:<name>` ... `spotify:end-group:<hash>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub hash: String,
    pub name: String,
    /// Playlist ids directly inside, in order.
    pub playlists: Vec<String>,
    /// Folders directly inside, by hash.
    pub folders: Vec<String>,
    pub parent: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rootlist {
    /// Every folder, outermost first.
    pub folders: Vec<Folder>,
    /// Playlist ids not inside any folder.
    pub top_playlists: Vec<String>,
    /// Hashes of folders not inside another folder.
    pub top_folders: Vec<String>,
    /// The raw order (uris), for placing new entries.
    pub items: Vec<String>,
    /// Playlists shown on your profile ("Add to profile").
    pub published: std::collections::HashSet<String>,
}

impl Rootlist {
    pub fn folder(&self, hash: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.hash == hash)
    }
    /// The folder a playlist sits in, if any.
    pub fn folder_of(&self, playlist_id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.playlists.iter().any(|p| p == playlist_id))
    }
    /// How many playlists and folders a folder holds, counted all the way down
    /// ("3 playlists" under a folder in Spotify).
    pub fn playlist_count(&self, hash: &str) -> usize {
        self.folder(hash).map_or(0, |f| {
            f.playlists.len() + f.folders.iter().map(|h| self.playlist_count(h)).sum::<usize>()
        })
    }
}

/// Folder names are stored `+`-for-space URL encoded.
fn decode_name(s: &str) -> String {
    let s = s.replace('+', " ");
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode_name(s: &str) -> String {
    let mut out = String::new();
    for b in s.split_whitespace().collect::<Vec<_>>().join(" ").bytes() {
        match b {
            b' ' => out.push('+'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn parse_rootlist(uris: &[String]) -> Rootlist {
    let mut r = Rootlist { items: uris.to_vec(), ..Default::default() };
    let mut stack: Vec<usize> = Vec::new();
    for uri in uris {
        if let Some(rest) = uri.strip_prefix("spotify:start-group:") {
            let (hash, name) = rest.split_once(':').unwrap_or((rest, ""));
            let parent = stack.last().map(|&i| r.folders[i].hash.clone());
            match &parent {
                Some(p) => {
                    let pi = *stack.last().unwrap();
                    r.folders[pi].folders.push(hash.to_string());
                    let _ = p;
                }
                None => r.top_folders.push(hash.to_string()),
            }
            r.folders.push(Folder {
                hash: hash.to_string(),
                name: decode_name(name),
                playlists: Vec::new(),
                folders: Vec::new(),
                parent,
            });
            stack.push(r.folders.len() - 1);
        } else if uri.starts_with("spotify:end-group:") {
            stack.pop();
        } else if let Some(id) = uri.strip_prefix("spotify:playlist:") {
            match stack.last() {
                Some(&i) => r.folders[i].playlists.push(id.to_string()),
                None => r.top_playlists.push(id.to_string()),
            }
        }
    }
    r
}

fn random_hash() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut x = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
        ^ (std::process::id() as u64).rotate_left(32);
    let mut s = String::new();
    for _ in 0..8 {
        // xorshift: the hash only has to be unique within one user's list.
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push_str(&format!("{:02x}", (x & 0xff) as u8));
    }
    s
}

fn item(uri: &str) -> Value {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    json!({"uri": uri, "attributes": {"timestamp": now.to_string(), "formatAttributes": [], "availableSignals": []}})
}

/// One rootlist edit, the shape the web player sends.
fn changes(ops: Vec<Value>) -> Value {
    json!({
        "deltas": [{"ops": ops, "info": {"source": {"client": "WEBPLAYER"}}}],
        "wantResultingRevisions": false,
        "wantSyncResult": false,
        "nonces": []
    })
}

/// Where a moved or added entry goes: before `uri`, or at the end.
fn position(before: Option<&str>) -> Value {
    match before {
        Some(u) => json!({"addBeforeItem": {"uri": u}}),
        None => json!({"addLast": true}),
    }
}

impl Social {
    async fn send(&self, method: reqwest::Method, url: &str, body: Option<Value>) -> Result<Value> {
        let token = self.token().await?;
        let mut req = self.http().request(method.clone(), url).bearer_auth(token).header("accept", "application/json");
        match body {
            Some(b) => req = req.json(&b),
            // Google's front end refuses a bodiless POST without Content-Length.
            None if method != reqwest::Method::GET => req = req.header("content-length", "0"),
            None => {}
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!("{method} {url} -> {status}: {}", text.chars().take(300).collect::<String>()));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    pub async fn username(&self) -> Result<String> {
        Ok(self.session().await?.username())
    }

    // ----------------------------------------------------------------- radio

    /// The radio playlist Spotify builds from a song, artist, album or
    /// playlist ("Go to song radio"): `spotify:playlist:37i9...`.
    pub async fn radio(&self, seed_uri: &str) -> Result<String> {
        let v = self
            .send(
                reqwest::Method::GET,
                &format!("{SP}/inspiredby-mix/v2/seed_to_playlist/{seed_uri}?response-format=json"),
                None,
            )
            .await?;
        v["mediaItems"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|m| m["uri"].as_str())
            .and_then(|u| u.strip_prefix("spotify:playlist:"))
            .map(str::to_string)
            .ok_or_else(|| anyhow!("no radio for {seed_uri}: {v}"))
    }

    // ------------------------------------------------------------ collection

    /// Spotify's other "collections": `ignoreinrecs` (Exclude from your taste
    /// profile) and `artistban` (Don't play this artist).
    pub async fn collection_contains(&self, set: &str, uris: &[String]) -> Result<Vec<bool>> {
        let user = self.username().await?;
        let items: Vec<Value> = uris.iter().map(|u| json!({"uri": u})).collect();
        let v = self
            .send(
                reqwest::Method::POST,
                &format!("{SP}/collection/v2/contains"),
                Some(json!({"username": user, "set": set, "items": items})),
            )
            .await?;
        Ok((0..uris.len()).map(|i| v["found"][i].as_bool().unwrap_or(false)).collect())
    }

    pub async fn collection_set(&self, set: &str, uri: &str, add: bool) -> Result<()> {
        let user = self.username().await?;
        let it = if add { json!({"uri": uri}) } else { json!({"uri": uri, "is_removed": true}) };
        self.send(
            reqwest::Method::POST,
            &format!("{SP}/collection/v2/write"),
            Some(json!({"username": user, "set": set, "items": [it]})),
        )
        .await?;
        Ok(())
    }

    // -------------------------------------------------------------- rootlist

    pub async fn rootlist(&self) -> Result<Rootlist> {
        let user = self.username().await?;
        let v = self
            .send(
                reqwest::Method::GET,
                &format!(
                    "{SP}/playlist/v2/user/{}/rootlist?decorate=revision,length,attributes,timestamp,owner&bustCache={}",
                    urlencode(&user),
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
                ),
                None,
            )
            .await?;
        let items = v["contents"]["items"].as_array().cloned().unwrap_or_default();
        let uris: Vec<String> = items.iter().filter_map(|i| i["uri"].as_str().map(str::to_string)).collect();
        let mut r = parse_rootlist(&uris);
        r.published = items
            .iter()
            .filter(|i| i["attributes"]["public"].as_bool() == Some(true))
            .filter_map(|i| i["uri"].as_str()?.strip_prefix("spotify:playlist:").map(str::to_string))
            .collect();
        Ok(r)
    }

    async fn rootlist_ops(&self, ops: Vec<Value>) -> Result<()> {
        let user = self.username().await?;
        self.send(
            reqwest::Method::POST,
            &format!("{SP}/playlist/v2/user/{}/rootlist/changes", urlencode(&user)),
            Some(changes(ops)),
        )
        .await?;
        Ok(())
    }

    /// A new, empty folder at the top of Your Library. Returns its hash.
    pub async fn create_folder(&self, name: &str, before: Option<&str>) -> Result<String> {
        let hash = random_hash();
        let start = format!("spotify:start-group:{hash}:{}", encode_name(name));
        let end = format!("spotify:end-group:{hash}");
        let mut add = position(before);
        add["items"] = json!([item(&start), item(&end)]);
        self.rootlist_ops(vec![json!({"kind": "ADD", "add": add})]).await?;
        Ok(hash)
    }

    /// The web player's rename: park a marker with a throwaway hash before the
    /// folder's start, drop the start, put the renamed start before the
    /// marker, drop the marker. (Entries are matched by hash, so the old and
    /// new start can't sit side by side.)
    pub async fn rename_folder(&self, hash: &str, name: &str) -> Result<()> {
        let start = format!("spotify:start-group:{hash}");
        let renamed = format!("spotify:start-group:{hash}:{}", encode_name(name));
        let temp = format!("spotify:start-group:{}:{}", random_hash(), encode_name(name));
        let add = |uri: &str, before: &str| {
            let mut a = position(Some(before));
            a["items"] = json!([item(uri)]);
            json!({"kind": "ADD", "add": a})
        };
        let rem = |uri: &str| json!({"kind": "REM", "rem": {"itemsAsKey": true, "items": [{"uri": uri}]}});
        self.rootlist_ops(vec![add(&temp, &start), rem(&start), add(&renamed, &temp), rem(&temp)]).await
    }

    /// Delete a folder and everything in it from Your Library (Spotify asks first).
    pub async fn remove_folder(&self, root: &Rootlist, hash: &str) -> Result<()> {
        let start = root.items.iter().position(|u| u.starts_with(&format!("spotify:start-group:{hash}")));
        let end = root.items.iter().position(|u| *u == format!("spotify:end-group:{hash}"));
        let (Some(s), Some(e)) = (start, end) else { return Err(anyhow!("folder {hash} not found")) };
        let items: Vec<Value> = root.items[s..=e].iter().map(|u| json!({"uri": u})).collect();
        self.rootlist_ops(vec![json!({"kind": "REM", "rem": {"itemsAsKey": true, "items": items}})]).await
    }

    /// Move a playlist into a folder (at its end), or out to the top level
    /// (`folder` None: to the top of the list, like Spotify's "Remove from folder").
    pub async fn move_to_folder(&self, playlist_id: &str, folder: Option<&str>) -> Result<()> {
        let uri = format!("spotify:playlist:{playlist_id}");
        let to = match folder {
            Some(h) => json!({"addBeforeItem": {"uri": format!("spotify:end-group:{h}")}}),
            None => json!({"addFirst": true}),
        };
        let mut mov = to;
        mov["items"] = json!([{"uri": uri}]);
        self.rootlist_ops(vec![json!({"kind": "MOV", "mov": mov})]).await
    }

    /// "Add to profile" / "Remove from profile".
    pub async fn set_on_profile(&self, playlist_id: &str, on: bool) -> Result<()> {
        self.rootlist_ops(vec![json!({"kind": "UPDATE_ITEM_ATTRIBUTES", "updateItemAttributes": {
            "item": {"uri": format!("spotify:playlist:{playlist_id}")},
            "newAttributes": {"values": {"public": on, "formatAttributes": [], "availableSignals": []}, "noValue": []}
        }})])
        .await
    }

    // ----------------------------------------------------------- invitations

    /// "Invite collaborators": a 7-day contributor token for the share link
    /// `https://open.spotify.com/playlist/<id>?pt=<token>`.
    pub async fn collaborator_link(&self, playlist_id: &str) -> Result<String> {
        let v = self
            .send(
                reqwest::Method::POST,
                &format!("{SP}/playlist-permission/v1/playlist/{playlist_id}/permission-grant"),
                Some(json!({"permission": {"permissionLevel": "CONTRIBUTOR"}, "ttlMs": 604_800_000u64})),
            )
            .await?;
        let token = v["token"].as_str().ok_or_else(|| anyhow!("no token: {v}"))?;
        Ok(format!("https://open.spotify.com/playlist/{playlist_id}?pt={token}"))
    }

    /// A Blend invite link to send to a friend.
    pub async fn blend_invite(&self) -> Result<String> {
        let v = self.send(reqwest::Method::POST, &format!("{SP}/blend-invitation/v1/generate"), None).await?;
        v["invite"].as_str().map(str::to_string).ok_or_else(|| anyhow!("no invite: {v}"))
    }

    // ------------------------------------------------------------------- Jam

    /// The Jam you're in, if any.
    pub async fn jam_current(&self) -> Result<Option<Jam>> {
        match self.send(reqwest::Method::GET, &format!("{SP}/social-connect/v2/sessions/current"), None).await {
            Ok(v) => Ok(Jam::parse(&v).filter(|j| j.active)),
            Err(e) if e.to_string().contains("404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Start a Jam hosted on `device_id` (or return the running one).
    pub async fn jam_start(&self, device_id: &str) -> Result<Jam> {
        let v = self
            .send(
                reqwest::Method::GET,
                &format!(
                    "{SP}/social-connect/v2/sessions/current_or_new?activate=true&local_device_id={device_id}&type=REMOTE"
                ),
                None,
            )
            .await?;
        Jam::parse(&v).ok_or_else(|| anyhow!("no jam in reply: {v}"))
    }

    pub async fn jam_end(&self, session_id: &str) -> Result<()> {
        self.send(reqwest::Method::DELETE, &format!("{SP}/social-connect/v3/sessions/{session_id}"), None).await?;
        Ok(())
    }

    // --------------------------------------------------------------- covers

    /// Replace a playlist's cover with a JPEG.
    pub async fn set_playlist_cover(&self, playlist_id: &str, jpeg: Vec<u8>) -> Result<()> {
        let token = self.token().await?;
        let resp = self
            .http()
            .post("https://image-upload.spotify.com/v4/playlist")
            .bearer_auth(&token)
            .header("content-type", "image/jpeg")
            .body(jpeg)
            .send()
            .await?;
        let status = resp.status();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        let upload = v["uploadToken"].as_str().ok_or_else(|| anyhow!("image upload -> {status}: {v}"))?;
        let reg = self
            .send(
                reqwest::Method::POST,
                &format!("{SP}/playlist/v2/playlist/{playlist_id}/register-image"),
                Some(json!({"uploadToken": upload})),
            )
            .await?;
        let picture = reg["picture"].as_str().ok_or_else(|| anyhow!("no picture id: {reg}"))?;
        self.send(
            reqwest::Method::POST,
            &format!("{SP}/playlist/v2/playlist/{playlist_id}/changes"),
            Some(json!({
                "deltas": [{"ops": [{"kind": "UPDATE_LIST_ATTRIBUTES", "updateListAttributes": {
                    "newAttributes": {"values": {"picture": picture, "formatAttributes": [], "pictureSize": []}, "noValue": []}
                }}], "info": {"source": {"client": "WEBPLAYER"}}}],
                "wantResultingRevisions": false, "wantSyncResult": false, "nonces": []
            })),
        )
        .await?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct JamMember {
    pub id: String,
    pub name: String,
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Jam {
    pub session_id: String,
    pub active: bool,
    pub is_owner: bool,
    /// The link friends open to join.
    pub link: String,
    pub members: Vec<JamMember>,
}

impl Jam {
    pub fn parse(v: &Value) -> Option<Jam> {
        let session_id = v["session_id"].as_str()?.to_string();
        let token = v["join_session_token"].as_str().unwrap_or_default();
        // `join_session_url` is an internal hm:// address; friends open this.
        let link = format!("https://open.spotify.com/socialsession/{token}");
        let members = v["session_members"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|m| JamMember {
                        id: m["id"].as_str().or(m["username"].as_str()).unwrap_or_default().to_string(),
                        name: m["display_name"].as_str().or(m["username"].as_str()).unwrap_or_default().to_string(),
                        image: m["image_url"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Jam {
            session_id,
            active: v["active"].as_bool().unwrap_or(true),
            is_owner: v["is_session_owner"].as_bool().unwrap_or(true),
            link,
            members,
        })
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The embed snippet Spotify's "Embed" dialog copies.
pub fn embed_code(kind: &str, id: &str) -> String {
    let height = if kind == "track" || kind == "episode" { 152 } else { 352 };
    format!(
        "<iframe style=\"border-radius:12px\" src=\"https://open.spotify.com/embed/{kind}/{id}?utm_source=generator\" width=\"100%\" height=\"{height}\" frameBorder=\"0\" allowfullscreen=\"\" allow=\"autoplay; clipboard-write; encrypted-media; fullscreen; picture-in-picture\" loading=\"lazy\"></iframe>"
    )
}

/// Spotify's content report form for an item.
pub fn report_url(uri: &str) -> String {
    format!("https://support.spotify.com/abuse?uri={}&platform=desktop-web", urlencode(uri))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_nest() {
        let uris: Vec<String> = [
            "spotify:playlist:a",
            "spotify:start-group:aaaa:Road+trips",
            "spotify:playlist:b",
            "spotify:start-group:bbbb:Old%20stuff",
            "spotify:playlist:c",
            "spotify:end-group:bbbb",
            "spotify:end-group:aaaa",
            "spotify:playlist:d",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let r = parse_rootlist(&uris);
        assert_eq!(r.top_playlists, vec!["a", "d"]);
        assert_eq!(r.top_folders, vec!["aaaa"]);
        let f = r.folder("aaaa").unwrap();
        assert_eq!(f.name, "Road trips");
        assert_eq!(f.playlists, vec!["b"]);
        assert_eq!(f.folders, vec!["bbbb"]);
        assert_eq!(r.folder("bbbb").unwrap().name, "Old stuff");
        assert_eq!(r.folder("bbbb").unwrap().parent.as_deref(), Some("aaaa"));
        assert_eq!(r.playlist_count("aaaa"), 2);
        assert_eq!(r.folder_of("c").unwrap().hash, "bbbb");
    }

    #[test]
    fn folder_names_round_trip() {
        for n in ["Road trips", "Rock & Roll", "café 2026"] {
            assert_eq!(decode_name(&encode_name(n)), n);
        }
        assert_eq!(encode_name("a  b"), "a+b");
    }

    #[test]
    fn jam_reply() {
        let v = json!({"session_id": "s1", "join_session_token": "tok", "active": true, "is_session_owner": true,
            "session_members": [{"id": "u1", "display_name": "Sam", "image_url": ""}]});
        let j = Jam::parse(&v).unwrap();
        assert_eq!(j.link, "https://open.spotify.com/socialsession/tok");
        assert_eq!(j.members[0].name, "Sam");
        assert_eq!(j.members[0].image, None);
    }

    /// Live: `cargo test probe_spclient -- --ignored --nocapture`. Read-only.
    #[test]
    #[ignore]
    fn probe_spclient() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let s = Social::new(crate::social::http_client());
            println!("user: {:?}", s.username().await);
            match s.rootlist().await {
                Ok(r) => println!(
                    "rootlist: {} items, {} folders {:?}, {} top playlists",
                    r.items.len(),
                    r.folders.len(),
                    r.folders.iter().map(|f| (&f.name, f.playlists.len())).collect::<Vec<_>>(),
                    r.top_playlists.len()
                ),
                Err(e) => println!("rootlist: {e:#}"),
            }
            println!("radio: {:?}", s.radio("spotify:track:4uLU6hMCjMI75M1A2tKUQC").await);
            println!(
                "ignoreinrecs: {:?}",
                s.collection_contains("ignoreinrecs", &["spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".into()]).await
            );
            println!(
                "artistban: {:?}",
                s.collection_contains("artistban", &["spotify:artist:4Z8W4fKeB5YxbusRsdQVPb".into()]).await
            );
            println!("jam current: {:?}", s.jam_current().await);
        });
    }

    /// Live round trips that leave the account as it was:
    /// `cargo test probe_writes -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_writes() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let s = Social::new(crate::social::http_client());
            let before = s.rootlist().await.unwrap();
            let pl = before.top_playlists.last().cloned().unwrap();
            let hash = s.create_folder("Riff test folder", None).await;
            println!("create_folder: {hash:?}");
            let hash = hash.unwrap();
            let r = s.rootlist().await.unwrap();
            println!("after create: {:?}", r.folder(&hash));
            println!("move in: {:?}", s.move_to_folder(&pl, Some(&hash)).await);
            let r = s.rootlist().await.unwrap();
            println!("after move: {:?}", r.folder(&hash).map(|f| f.playlists.clone()));
            println!("rename: {:?}", s.rename_folder(&hash, "Riff test 2").await);
            let r = s.rootlist().await.unwrap();
            println!("after rename: {:?}", r.folder(&hash).map(|f| f.name.clone()));
            println!("move out: {:?}", s.move_to_folder(&pl, None).await);
            let r = s.rootlist().await.unwrap();
            println!("remove folder: {:?}", s.remove_folder(&r, &hash).await);
            let after = s.rootlist().await.unwrap();
            println!("folders left: {}, items {} -> {}, first item now {:?}", after.folders.len(), before.items.len(), after.items.len(), after.items.first());
            // Put the playlist back where it was (the end).
            if after.items.first().map(|u| u.ends_with(&pl)) == Some(true) && before.items.last().map(|u| u.ends_with(&pl)) == Some(true) {
                let r = s.rootlist_ops(vec![json!({"kind": "MOV", "mov": {"addLast": true, "items": [{"uri": format!("spotify:playlist:{pl}")}]}})]).await;
                println!("restore order: {r:?}");
            }
            let back = s.rootlist().await.unwrap();
            println!("order restored: {}", back.items == before.items);

            let uri = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".to_string();
            println!("exclude: {:?}", s.collection_set("ignoreinrecs", &uri, true).await);
            println!("contains: {:?}", s.collection_contains("ignoreinrecs", std::slice::from_ref(&uri)).await);
            println!("include: {:?}", s.collection_set("ignoreinrecs", &uri, false).await);
            println!("contains: {:?}", s.collection_contains("ignoreinrecs", std::slice::from_ref(&uri)).await);

            println!("collab link: {:?}", s.collaborator_link(&pl).await.map(|l| l.split("?pt=").next().unwrap_or_default().to_string()));
            println!("blend invite: {:?}", s.blend_invite().await.map(|l| l.chars().take(40).collect::<String>()));
        });
    }

    /// Live: start a Jam on an available device and end it at once.
    #[test]
    #[ignore]
    fn probe_jam() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let s = Social::new(crate::social::http_client());
            let token = s.token().await.unwrap();
            let v: Value = s.http().get("https://api.spotify.com/v1/me/player/devices").bearer_auth(&token).send().await.unwrap().json().await.unwrap();
            let devices: Vec<(String, String)> = v["devices"].as_array().cloned().unwrap_or_default().iter()
                .map(|d| (d["id"].as_str().unwrap_or_default().to_string(), d["name"].as_str().unwrap_or_default().to_string())).collect();
            println!("devices: {:?}", devices.iter().map(|d| &d.1).collect::<Vec<_>>());
            let id = devices.first().map(|d| d.0.clone()).unwrap_or_default(); let id = &id;
            match s.jam_start(id).await {
                Ok(j) => {
                    println!("jam: active {} owner {} members {} link host {:?}", j.active, j.is_owner, j.members.len(), j.link.split('/').take(4).collect::<Vec<_>>());
                    println!("current: {:?}", s.jam_current().await.map(|j| j.map(|j| j.session_id == j.session_id)));
                    println!("end: {:?}", s.jam_end(&j.session_id).await);
                    println!("current after end: {:?}", s.jam_current().await.map(|j| j.is_some()));
                }
                Err(e) => println!("jam start: {e:#}"),
            }
        });
    }

    #[test]
    #[ignore]
    fn probe_rootlist_raw() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let s = Social::new(crate::social::http_client());
            let user = s.username().await.unwrap();
            let v = s.send(reqwest::Method::GET, &format!("{SP}/playlist/v2/user/{user}/rootlist?decorate=revision,length,attributes,timestamp,owner"), None).await.unwrap();
            let items = v["contents"]["items"].as_array().unwrap();
            for i in items.iter().take(3) { println!("item: {i}"); }
            println!("meta0: {}", v["contents"]["metaItems"].get(0).cloned().unwrap_or_default());
            println!("keys: {:?}", v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()));
            println!("public count: {}", items.iter().filter(|i| i["attributes"]["public"].as_bool() == Some(true)).count());
        });
    }

    /// For screenshots: a "Riff test" folder at the end holding the last playlist.
    #[test]
    #[ignore]
    fn probe_folder_setup() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let s = Social::new(crate::social::http_client());
            let r = s.rootlist().await.unwrap();
            let pl = r.top_playlists.last().cloned().unwrap();
            std::fs::write(std::env::temp_dir().join("riff-folder-probe"), r.items.join("\n")).unwrap();
            let h = s.create_folder("Riff test", None).await.unwrap();
            s.move_to_folder(&pl, Some(&h)).await.unwrap();
            println!("folder {h} holds {pl}");
        });
    }

    /// Undo probe_folder_setup and check the list matches what it was.
    #[test]
    #[ignore]
    fn probe_folder_cleanup() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let s = Social::new(crate::social::http_client());
            let before: Vec<String> = std::fs::read_to_string(std::env::temp_dir().join("riff-folder-probe"))
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect();
            for _ in 0..3 {
                let r = s.rootlist().await.unwrap();
                let Some(f) = r.folders.iter().find(|f| f.name.starts_with("Riff test")).cloned() else { break };
                for p in &f.playlists {
                    s.rootlist_ops(vec![json!({"kind": "MOV", "mov": {"addLast": true, "items": [{"uri": format!("spotify:playlist:{p}")}]}})]).await.unwrap();
                }
                let r = s.rootlist().await.unwrap();
                s.remove_folder(&r, &f.hash).await.unwrap();
            }
            let after = s.rootlist().await.unwrap();
            println!("restored: {} ({} folders)", after.items == before, after.folders.len());
        });
    }

    #[test]
    #[ignore]
    fn probe_my_playlists() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let s = Social::new(crate::social::http_client());
            let token = s.token().await.unwrap();
            let v: Value = s.http().get("https://api.spotify.com/v1/me/playlists?limit=5").bearer_auth(&token).send().await.unwrap().json().await.unwrap();
            println!("first: {:?}", v["items"].as_array().map(|a| a.iter().map(|p| (p["name"].as_str().unwrap_or("").to_string(), p["id"].as_str().unwrap_or("").to_string())).collect::<Vec<_>>()));
            let r = s.rootlist().await.unwrap();
            println!("rootlist has: {:?}", r.items.iter().filter(|u| u.contains(&std::env::var("PID").unwrap_or_default())).collect::<Vec<_>>());
        });
    }
}

//! Bilibili video audio: a pasted link or bare video id becomes playable
//! tracks. A multi-part video is imported part by part, unless the link names
//! one page. The audio itself is only resolved when playback starts, because
//! Bilibili's stream URLs are short-lived.
use crate::music::track::{SOURCE_BILIBILI, Track};
use serde::Deserialize;
use serde_json::Value;

const ORIGIN: &str = "https://www.bilibili.com";
const API_ORIGIN: &str = "https://api.bilibili.com";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

/// A video reference: either a `BV…` id or an `av…` numeric id, plus the page
/// of a multi-part video when the link names one.
#[derive(Clone, Debug, PartialEq)]
struct VideoRef {
    id: String,
    page: Option<u32>,
}

#[derive(Clone, Debug)]
struct ResolvedVideo {
    bvid: String,
    cid: u64,
    page: u32,
    title: String,
    uploader: String,
    cover: String,
    duration: u64,
    webpage_url: String,
}

#[derive(Debug, Deserialize)]
struct ApiResponse<T> {
    code: i64,
    #[serde(default)]
    message: String,
    data: Option<T>,
}

#[derive(Debug, Deserialize)]
struct ViewData {
    #[serde(default)]
    bvid: String,
    #[serde(default)]
    cid: Option<u64>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    pic: String,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    owner: Option<ViewOwner>,
    #[serde(default)]
    pages: Vec<ViewPage>,
}

#[derive(Debug, Deserialize)]
struct ViewOwner {
    #[serde(default)]
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
struct ViewPage {
    #[serde(default)]
    cid: u64,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    part: String,
    #[serde(default)]
    duration: u64,
}

/// Whether `text` is a Bilibili video link or a bare video id, rather than a
/// search phrase.
///
/// A link that looks like Bilibili's but cannot be read stays a link: falling
/// back to a text search would silently produce unrelated songs.
pub fn is_video_link(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("bilibili.com") || lower.contains("b23.tv") || lower.contains("bili2233.cn")
    {
        return true;
    }
    video_ref(text).is_some()
}

/// Reads the video behind `text` into queue-ready tracks: one per part for a
/// multi-part video that the link did not narrow to a page.
pub async fn tracks_from_link(text: String) -> Result<Vec<Track>, String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("Paste a Bilibili video link first.".into());
    }
    let text = resolve_short_link(&text).await?;
    let reference = video_ref(&text)
        .ok_or("That Bilibili link does not name a video. Paste a video page link or its BV id.")?;
    let tracks = tracks_from_ref(&reference).await?;
    if tracks.is_empty() {
        Err("No parts found for this Bilibili video.".into())
    } else {
        Ok(tracks)
    }
}

/// Audio-only stream URLs for a track created by [`tracks_from_link`], best
/// quality first. The caller must download them with [`media_client`].
pub async fn audio_urls(track_id: &str) -> Result<Vec<String>, String> {
    let reference = parse_track_id(track_id)?;
    let video = resolve_video(&reference).await?;
    let urls = audio_stream_urls(&video).await?;
    if urls.is_empty() {
        return Err("No audio-only stream found for this Bilibili video.".into());
    }
    Ok(urls)
}

/// The client Bilibili's media hosts expect: a browser user agent and a
/// bilibili.com referer.
pub fn media_client() -> Result<reqwest::Client, String> {
    crate::providers::streaming::media_client(ORIGIN)
}

fn client() -> Result<reqwest::Client, String> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::REFERER,
        reqwest::header::HeaderValue::from_static(ORIGIN),
    );
    headers.insert(
        reqwest::header::ORIGIN,
        reqwest::header::HeaderValue::from_static(ORIGIN),
    );
    reqwest::Client::builder()
        .user_agent(UA)
        .default_headers(headers)
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|err| format!("Bilibili client unavailable: {err}"))
}

/// b23.tv and bili2233.cn wrap a video page, and only a redirect reveals it.
async fn resolve_short_link(text: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("b23.tv") && !lower.contains("bili2233.cn") {
        return Ok(text.to_string());
    }
    let Some(url) = first_url(text) else {
        return Ok(text.to_string());
    };
    let url = if url.starts_with("//") {
        format!("https:{url}")
    } else if !url.contains("://") {
        format!("https://{url}")
    } else {
        url
    };
    let response = client()?
        .get(&url)
        .send()
        .await
        .map_err(|err| format!("Bilibili short link unavailable: {err}"))?;
    Ok(response.url().as_str().to_string())
}

fn first_url(text: &str) -> Option<String> {
    let start = text.find("http").or_else(|| text.find("b23.tv"))?;
    let candidate = &text[start..];
    let end = candidate
        .find(|ch: char| ch.is_whitespace())
        .unwrap_or(candidate.len());
    Some(candidate[..end].to_string())
}

async fn tracks_from_ref(reference: &VideoRef) -> Result<Vec<Track>, String> {
    let view = view(reference).await?;
    let uploader = view
        .owner
        .as_ref()
        .map(|owner| clean_or(&owner.name, "Bilibili"))
        .unwrap_or_else(|| "Bilibili".to_string());
    let fallback_cid = view.cid.filter(|cid| *cid > 0);
    let parts: Vec<ViewPage> = if reference.page.is_some() || view.pages.len() <= 1 {
        // One page was asked for, or there is only one to import.
        let wanted = reference.page.unwrap_or(1).max(1);
        let selected = view
            .pages
            .iter()
            .find(|page| page.page == wanted)
            .or_else(|| view.pages.first());
        match (selected, fallback_cid) {
            (Some(page), _) => vec![page.clone()],
            (None, Some(cid)) => vec![ViewPage {
                cid,
                page: wanted,
                part: String::new(),
                duration: view.duration,
            }],
            (None, None) => return Err("Bilibili video cid is missing.".to_string()),
        }
    } else {
        view.pages.clone()
    };
    let multiple = parts.len() > 1;
    let mut tracks = Vec::with_capacity(parts.len());
    for part in parts {
        if part.cid == 0 {
            continue;
        }
        let page = part.page.max(1);
        // A part's own name is the song; the collection title becomes the
        // album, so a 40-song collection does not read as 40 identical rows.
        let title = if multiple && !part.part.trim().is_empty() {
            part.part.trim().to_string()
        } else {
            clean_or(&view.title, "Bilibili audio")
        };
        let video = ResolvedVideo {
            bvid: view.bvid.clone(),
            cid: part.cid,
            page,
            title,
            uploader: uploader.clone(),
            cover: view.pic.clone(),
            duration: if part.duration > 0 {
                part.duration
            } else if multiple {
                0
            } else {
                view.duration
            },
            webpage_url: format!("{ORIGIN}/video/{}?p={page}", view.bvid),
        };
        tracks.push(track(&video, multiple.then_some(view.title.as_str())));
    }
    Ok(tracks)
}

fn track(video: &ResolvedVideo, album: Option<&str>) -> Track {
    Track {
        source: SOURCE_BILIBILI.to_string(),
        id: track_id(video),
        media_id: String::new(),
        stream_url: String::new(),
        name: video.title.clone(),
        artist: video.uploader.clone(),
        album: clean_or(album.unwrap_or("Bilibili"), "Bilibili"),
        cover: normalize_image_url(&video.cover),
        duration: (video.duration > 0).then_some(video.duration),
    }
}

async fn view(reference: &VideoRef) -> Result<ViewData, String> {
    let key = if is_bvid(&reference.id) { "bvid" } else { "aid" };
    let value = if is_bvid(&reference.id) {
        reference.id.as_str()
    } else {
        reference.id.trim_start_matches("av")
    };
    let url = format!(
        "{API_ORIGIN}/x/web-interface/view?{key}={}",
        urlencoding::encode(value)
    );
    let response: ApiResponse<ViewData> = client()?
        .get(url)
        .send()
        .await
        .map_err(|err| format!("Bilibili metadata unavailable: {err}"))?
        .json()
        .await
        .map_err(|err| format!("Invalid Bilibili metadata: {err}"))?;
    if response.code != 0 {
        return Err(api_error("Bilibili metadata unavailable", &response));
    }
    let mut data = response
        .data
        .ok_or_else(|| "Bilibili metadata is missing.".to_string())?;
    if data.bvid.trim().is_empty() {
        data.bvid = reference.id.clone();
    }
    Ok(data)
}

async fn resolve_video(reference: &VideoRef) -> Result<ResolvedVideo, String> {
    let data = view(reference).await?;
    let page = reference.page.unwrap_or(1).max(1);
    let selected = data
        .pages
        .iter()
        .find(|item| item.page == page)
        .or_else(|| data.pages.first());
    let cid = selected
        .map(|item| item.cid)
        .filter(|cid| *cid > 0)
        .or(data.cid)
        .ok_or_else(|| "Bilibili video cid is missing.".to_string())?;
    // Only a multi-part video benefits from the page number and part name.
    let title = selected
        .filter(|item| data.pages.len() > 1 && !item.part.trim().is_empty())
        .map(|item| item.part.trim().to_string())
        .unwrap_or_else(|| data.title.clone());
    Ok(ResolvedVideo {
        webpage_url: format!("{ORIGIN}/video/{}?p={page}", data.bvid),
        bvid: data.bvid,
        cid,
        page,
        title: clean_or(&title, "Bilibili audio"),
        uploader: data
            .owner
            .map(|owner| clean_or(&owner.name, "Bilibili"))
            .unwrap_or_else(|| "Bilibili".to_string()),
        cover: data.pic,
        duration: data.duration,
    })
}

async fn audio_stream_urls(video: &ResolvedVideo) -> Result<Vec<String>, String> {
    let url = format!(
        "{API_ORIGIN}/x/player/playurl?bvid={}&cid={}&fnval=4048&try_look=1",
        urlencoding::encode(&video.bvid),
        video.cid
    );
    let response: Value = client()?
        .get(url)
        .header(reqwest::header::REFERER, video.webpage_url.as_str())
        .send()
        .await
        .map_err(|err| format!("Bilibili play info unavailable: {err}"))?
        .json()
        .await
        .map_err(|err| format!("Invalid Bilibili play info: {err}"))?;
    let code = response.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let message = response
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("request failed");
        return Err(format!(
            "Bilibili play info unavailable: {message} ({code})"
        ));
    }
    let dash = response.get("data").and_then(|data| data.get("dash"));
    let mut candidates = Vec::new();
    for key in ["flac", "dolby"] {
        if let Some(audio) = dash
            .and_then(|dash| dash.get(key))
            .and_then(|item| item.get("audio"))
        {
            match audio {
                Value::Array(items) => candidates.extend(items.iter().filter_map(stream_from)),
                Value::Object(_) => candidates.extend(stream_from(audio)),
                _ => {}
            }
        }
    }
    if let Some(items) = dash
        .and_then(|dash| dash.get("audio"))
        .and_then(Value::as_array)
    {
        candidates.extend(items.iter().filter_map(stream_from));
    }
    // Highest bandwidth first: that is the least compressed audio Bilibili
    // offers for this video. Later duplicates are dropped, keeping order.
    candidates.sort_by_key(|stream| std::cmp::Reverse(stream.0));
    let mut urls: Vec<String> = Vec::new();
    for (_, stream_urls) in candidates {
        for url in stream_urls {
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    Ok(urls)
}

/// A stream's bandwidth and its mirror URLs.
fn stream_from(audio: &Value) -> Option<(u64, Vec<String>)> {
    let urls = mirror_urls(audio);
    if urls.is_empty() {
        return None;
    }
    Some((
        audio.get("bandwidth").and_then(Value::as_u64).unwrap_or(0),
        urls,
    ))
}

fn mirror_urls(audio: &Value) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(url) = first_string(audio, &["baseUrl", "base_url", "url"]) {
        urls.push(url);
    }
    if let Some(items) = audio
        .get("backupUrl")
        .or_else(|| audio.get("backup_url"))
        .and_then(Value::as_array)
    {
        for url in items.iter().filter_map(Value::as_str) {
            if !url.is_empty() && !urls.iter().any(|item| item == url) {
                urls.push(url.to_string());
            }
        }
    }
    urls
}

fn first_string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn api_error<T>(prefix: &str, response: &ApiResponse<T>) -> String {
    format!(
        "{prefix}: {} ({})",
        clean_or(&response.message, "request failed"),
        response.code
    )
}

fn clean_or(value: &str, fallback: &str) -> String {
    let text = value.trim();
    if text.is_empty() {
        fallback.to_string()
    } else {
        text.to_string()
    }
}

fn normalize_image_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{rest}")
    } else if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

/// A page of a multi-part video gets its own id, so its cache and queue entry
/// never collide with page one.
fn track_id(video: &ResolvedVideo) -> String {
    if video.page <= 1 {
        video.bvid.clone()
    } else {
        format!("{}:p{}", video.bvid, video.page)
    }
}

fn parse_track_id(id: &str) -> Result<VideoRef, String> {
    let (id, page) = id
        .split_once(":p")
        .map(|(id, page)| (id, page.parse::<u32>().ok()))
        .unwrap_or((id, None));
    let mut reference =
        video_ref(id).ok_or_else(|| "Invalid Bilibili track id.".to_string())?;
    reference.page = page.filter(|page| *page > 0);
    Ok(reference)
}

fn video_ref(text: &str) -> Option<VideoRef> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // A link never contains whitespace, so a sentence that carries one is
    // searched token by token before it is given up on.
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.len() > 1 {
        return tokens.into_iter().find_map(single_video_ref);
    }
    single_video_ref(text)
}

fn single_video_ref(text: &str) -> Option<VideoRef> {
    let page = query_param(text, "p")
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|page| *page > 0);
    let id = extract_bvid(text).or_else(|| extract_avid(text))?;
    Some(VideoRef { id, page })
}

fn is_bvid(id: &str) -> bool {
    id.starts_with("BV") || id.starts_with("bv")
}

/// `BV` plus ten base-58-ish characters is how Bilibili writes a video id.
fn extract_bvid(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(index) = lower[from..].find("bv") {
        let start = from + index;
        let candidate = text[start..]
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric())
            .collect::<String>();
        if candidate.len() == 12 {
            return Some(format!("BV{}", &candidate[2..]));
        }
        from = start + 2;
        if from >= lower.len() {
            break;
        }
    }
    None
}

fn extract_avid(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(index) = lower[from..].find("av") {
        let start = from + index;
        let digits = text[start + 2..]
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<String>();
        if digits.len() >= 2 {
            return Some(format!("av{digits}"));
        }
        from = start + 2;
        if from >= lower.len() {
            break;
        }
    }
    None
}

/// One `?key=value` from a link, ignoring the fragment.
fn query_param<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let query = text.split_once('?')?.1;
    let query = query.split_once('#').map_or(query, |(query, _)| query);
    query.split('&').find_map(|part| {
        let (item_key, value) = part.split_once('=')?;
        item_key.eq_ignore_ascii_case(key).then_some(value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_shared_search_card_link() {
        let link = "https://www.bilibili.com/video/BV1jM8i6BEWL/?spm_id_from=333.337.search-card.all.click&vd_source=6603016c0f602d079e3f53f0b71602e5";
        assert!(is_video_link(link));
        let reference = video_ref(link).expect("video ref");
        assert_eq!(reference.id, "BV1jM8i6BEWL");
        assert_eq!(reference.page, None);
    }

    #[test]
    fn reads_a_bare_id() {
        assert!(is_video_link("BV1jM8i6BEWL"));
        assert_eq!(video_ref("BV1jM8i6BEWL").expect("ref").id, "BV1jM8i6BEWL");
        assert!(!is_video_link("a song named BV"));
        assert!(!is_video_link("BV1jM8i6BEW"));
    }

    #[test]
    fn reads_pages_and_av_ids() {
        let reference =
            video_ref("https://www.bilibili.com/video/BV1jM8i6BEWL/?p=3").expect("ref");
        assert_eq!(reference.page, Some(3));
        assert_eq!(video_ref("av170001").expect("ref").id, "av170001");
        assert_eq!(parse_track_id("BV1jM8i6BEWL:p2").unwrap().page, Some(2));
    }

    #[test]
    fn video_ids_round_trip_through_track_ids() {
        let video = ResolvedVideo {
            bvid: "BV1jM8i6BEWL".into(),
            cid: 1,
            page: 2,
            title: String::new(),
            uploader: String::new(),
            cover: String::new(),
            duration: 0,
            webpage_url: String::new(),
        };
        assert_eq!(track_id(&video), "BV1jM8i6BEWL:p2");
        let reference = parse_track_id(&track_id(&video)).expect("ref");
        assert_eq!(reference.id, "BV1jM8i6BEWL");
        assert_eq!(reference.page, Some(2));
    }

    #[test]
    fn finds_a_link_inside_a_sentence() {
        let reference = video_ref("look https://www.bilibili.com/video/BV1jM8i6BEWL/?p=2 here")
            .expect("ref");
        assert_eq!(reference.id, "BV1jM8i6BEWL");
        assert_eq!(reference.page, Some(2));
    }

    #[test]
    fn ordinary_queries_stay_queries() {
        assert!(!is_video_link("晴天 周杰伦"));
        assert!(!is_video_link("The Sound of Silence"));
        assert!(is_video_link("https://b23.tv/abc123"));
    }

    #[test]
    fn a_pasted_link_names_every_part_of_a_collection() {
        // The shape of the shared search-card link: params after the path must
        // not be mistaken for a page number.
        let link = "https://www.bilibili.com/video/BV1jM8i6BEWL/?spm_id_from=333.337.search-card.all.click&vd_source=6603016c0f602d079e3f53f0b71602e5";
        let reference = video_ref(link).expect("ref");
        assert_eq!(reference.page, None, "no page means the whole collection");
        let two = video_ref("https://www.bilibili.com/video/BV1jM8i6BEWL?p=2").expect("ref");
        assert_eq!(two.page, Some(2));
    }

    /// Not part of the default run: it needs the network.
    #[tokio::test]
    #[ignore = "needs network access to bilibili.com"]
    async fn live_link_resolves_audio() {
        use crate::providers::streaming::RemoteMedia;
        let tracks = tracks_from_link("https://www.bilibili.com/video/BV1jM8i6BEWL/".into())
            .await
            .expect("tracks");
        assert!(!tracks.is_empty());
        assert!(tracks.iter().all(|track| track.source == SOURCE_BILIBILI));
        let urls = audio_urls(&tracks[0].id).await.expect("audio urls");
        assert!(!urls.is_empty());
        // The decoder resolves the container's rate and channel count before
        // `prepare` returns, so this also proves Bilibili's MP4 audio decodes.
        let target = std::env::temp_dir().join(format!(
            "caps-bilibili-test-{}.audio",
            std::process::id()
        ));
        let source = RemoteMedia {
            client: media_client().expect("media client"),
            urls,
        }
        .prepare(&target)
        .await
        .expect("stream");
        assert!(rodio::Source::sample_rate(&source).get() > 0);
        assert!(rodio::Source::channels(&source).get() > 0);
        drop(source);
        let _ = std::fs::remove_file(&target);
    }
}

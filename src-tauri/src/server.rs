use std::{
    collections::HashMap,
    net::TcpStream,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    extract::{Query, State},
    http::{
        header::{self, HeaderValue},
        HeaderMap, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::TryStreamExt;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State as TauriState};
use tempfile::tempdir;
use tower_http::cors::{Any, CorsLayer};
use url::Url;

use crate::ServerProcess;

const HOST: &str = "127.0.0.1";
const PORT: u16 = 4321;
const USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/146.0.0.0 Safari/537.36";

#[derive(Clone)]
struct AppState {
    client: Client,
    synced_cookies: Arc<tokio::sync::RwLock<HashMap<String, SyncedCookie>>>,
    public_dir: PathBuf,
}

#[derive(Clone)]
struct SyncedCookie {
    cookie: String,
    browser: String,
    source: String,
    updated_at: String,
}

#[derive(Debug)]
struct AppError {
    status: StatusCode,
    message: String,
}

#[derive(Deserialize)]
struct ResolveRequest {
    url: Option<String>,
    cookie: Option<String>,
}

#[derive(Deserialize)]
struct ExtensionCookieRequest {
    platform: Option<String>,
    cookie: Option<String>,
    browser: Option<String>,
}

#[derive(Deserialize)]
struct SyncedCookieQuery {
    platform: Option<String>,
}

#[derive(Deserialize)]
struct DownloadQuery {
    platform: Option<String>,
    remote: Option<String>,
    filename: Option<String>,
}

#[derive(Deserialize)]
struct MergedDownloadQuery {
    platform: Option<String>,
    video: Option<String>,
    audio: Option<String>,
    filename: Option<String>,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let body = Json(json!({ "error": self.message }));
        (self.status, body).into_response()
    }
}

pub fn ensure_local_server(
    app: &AppHandle,
    process_state: &TauriState<'_, ServerProcess>,
) -> tauri::Result<()> {
    if wait_for_health(Duration::from_millis(800)) {
        return Ok(());
    }

    let public_dir =
        resolve_public_dir(app).ok_or_else(|| tauri::Error::AssetNotFound("public".into()))?;

    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|error| tauri::Error::Io(std::io::Error::other(error.to_string())))?;

    let state = AppState {
        client,
        synced_cookies: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
        public_dir,
    };

    let handle = tauri::async_runtime::spawn(async move {
        if let Err(error) = run_server(state).await {
            eprintln!("local rust server stopped: {}", error.message);
        }
    });

    *process_state.0.lock().expect("server state poisoned") = Some(handle);

    if wait_for_health(Duration::from_secs(12)) {
        return Ok(());
    }

    Err(tauri::Error::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "local rust server did not become healthy in time",
    )))
}

pub fn stop_local_server(_app: &AppHandle, process_state: &TauriState<'_, ServerProcess>) {
    let handle = {
        let mut guard = process_state.0.lock().expect("server state poisoned");
        guard.take()
    };

    if let Some(handle) = handle {
        handle.abort();
    }
}

async fn run_server(state: AppState) -> Result<(), AppError> {
    let router = Router::new()
        .route("/", get(index))
        .route("/app.css", get(app_css))
        .route("/app.js", get(app_js))
        .route("/api/health", get(api_health))
        .route("/api/resolve", post(api_resolve).options(options_handler))
        .route(
            "/api/extension-cookie",
            post(api_extension_cookie).options(options_handler),
        )
        .route("/api/synced-cookie", get(api_synced_cookie))
        .route("/api/download", get(api_download).head(api_download_head))
        .route(
            "/api/download-merged",
            get(api_download_merged).head(api_download_merged_head),
        )
        .with_state(state)
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );

    let listener = tokio::net::TcpListener::bind((HOST, PORT))
        .await
        .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;

    axum::serve(listener, router)
        .await
        .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

async fn options_handler() -> impl IntoResponse {
    StatusCode::NO_CONTENT
}

async fn index(State(state): State<AppState>) -> Result<Response, AppError> {
    static_file(&state.public_dir, "index.html", "text/html; charset=utf-8").await
}

async fn app_css(State(state): State<AppState>) -> Result<Response, AppError> {
    static_file(&state.public_dir, "app.css", "text/css; charset=utf-8").await
}

async fn app_js(State(state): State<AppState>) -> Result<Response, AppError> {
    static_file(
        &state.public_dir,
        "app.js",
        "application/javascript; charset=utf-8",
    )
    .await
}

async fn api_health() -> impl IntoResponse {
    Json(json!({ "ok": true }))
}

async fn api_extension_cookie(
    State(state): State<AppState>,
    Json(payload): Json<ExtensionCookieRequest>,
) -> Result<impl IntoResponse, AppError> {
    let platform = normalize_platform(payload.platform.as_deref())?;
    let cookie = payload.cookie.unwrap_or_default().trim().to_string();
    if cookie.is_empty() {
        return Err(http_error(StatusCode::BAD_REQUEST, "缺少 cookie 内容"));
    }

    let record = SyncedCookie {
        cookie,
        browser: payload.browser.unwrap_or_else(|| "chrome".to_string()),
        source: "extension".to_string(),
        updated_at: chrono_like_now(),
    };

    state
        .synced_cookies
        .write()
        .await
        .insert(platform.clone(), record.clone());

    Ok(Json(json!({
        "ok": true,
        "platform": platform,
        "updatedAt": record.updated_at
    })))
}

async fn api_synced_cookie(
    State(state): State<AppState>,
    Query(query): Query<SyncedCookieQuery>,
) -> Result<impl IntoResponse, AppError> {
    let platform = normalize_platform(query.platform.as_deref())?;
    let record = state.synced_cookies.read().await.get(&platform).cloned();

    Ok(Json(json!({
        "ok": true,
        "platform": platform,
        "cookie": record.as_ref().map(|item| item.cookie.clone()).unwrap_or_default(),
        "browser": record.as_ref().map(|item| item.browser.clone()),
        "source": record.as_ref().map(|item| item.source.clone()),
        "updatedAt": record.as_ref().map(|item| item.updated_at.clone())
    })))
}

async fn api_resolve(
    State(state): State<AppState>,
    Json(payload): Json<ResolveRequest>,
) -> Result<impl IntoResponse, AppError> {
    let source = normalize_source(payload.url.as_deref())?;
    let details = resolve_source(&state, &source, payload.cookie.as_deref()).await?;
    Ok(Json(details))
}

async fn api_download(
    State(state): State<AppState>,
    Query(query): Query<DownloadQuery>,
) -> Result<Response, AppError> {
    proxy_download(&state, query, false).await
}

async fn api_download_head(
    State(state): State<AppState>,
    Query(query): Query<DownloadQuery>,
) -> Result<Response, AppError> {
    proxy_download(&state, query, true).await
}

async fn api_download_merged(
    State(state): State<AppState>,
    Query(query): Query<MergedDownloadQuery>,
) -> Result<Response, AppError> {
    merged_download(&state, query, false).await
}

async fn api_download_merged_head(
    State(_state): State<AppState>,
    Query(query): Query<MergedDownloadQuery>,
) -> Result<Response, AppError> {
    let filename = sanitize_file_name(query.filename.as_deref().unwrap_or("video.mp4"));
    attachment_response("video/mp4", &filename, Body::empty(), None)
}

async fn static_file(
    public_dir: &Path,
    file_name: &str,
    content_type: &str,
) -> Result<Response, AppError> {
    let content = tokio::fs::read(public_dir.join(file_name))
        .await
        .map_err(|error| http_error(StatusCode::NOT_FOUND, error.to_string()))?;

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(content))
        .expect("static response"))
}

async fn resolve_source(
    state: &AppState,
    source: &str,
    cookie: Option<&str>,
) -> Result<Value, AppError> {
    match detect_platform(source)? {
        "bilibili" => {
            resolve_bilibili_video(state, &to_bilibili_video_page_url(source)?, cookie).await
        }
        "youtube" => {
            resolve_youtube_video(state, &to_youtube_video_page_url(source)?, cookie).await
        }
        _ => Err(http_error(StatusCode::BAD_REQUEST, "不支持的平台参数")),
    }
}

fn detect_platform(source: &str) -> Result<&'static str, AppError> {
    if source.is_empty() {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            "请输入 Bilibili 或 YouTube 视频链接。",
        ));
    }

    if source.starts_with("BV") || source.starts_with("bv") || is_av_id(source) {
        return Ok("bilibili");
    }

    if is_youtube_id(source) {
        return Ok("youtube");
    }

    if !source.starts_with("http://") && !source.starts_with("https://") {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            "无法识别输入。请提供 Bilibili/YouTube 视频链接，或 BV/AV/YouTube 视频 ID。",
        ));
    }

    let url = Url::parse(source)
        .map_err(|_| http_error(StatusCode::BAD_REQUEST, "输入链接格式不正确。"))?;
    let hostname = url.host_str().unwrap_or_default().to_lowercase();

    if hostname.ends_with("bilibili.com") {
        return Ok("bilibili");
    }
    if hostname == "youtu.be" || hostname.ends_with("youtube.com") {
        return Ok("youtube");
    }

    Err(http_error(
        StatusCode::BAD_REQUEST,
        "当前只支持 bilibili.com 和 youtube.com / youtu.be 视频链接。",
    ))
}

fn normalize_source(value: Option<&str>) -> Result<String, AppError> {
    let raw = value.unwrap_or_default().trim();
    if raw.is_empty() {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            "请输入 Bilibili 或 YouTube 视频链接。",
        ));
    }
    Ok(raw.to_string())
}

fn normalize_platform(value: Option<&str>) -> Result<String, AppError> {
    let raw = value.unwrap_or_default().trim().to_lowercase();
    if raw == "bilibili" || raw == "youtube" {
        Ok(raw)
    } else {
        Err(http_error(StatusCode::BAD_REQUEST, "不支持的平台参数"))
    }
}

fn to_bilibili_video_page_url(source: &str) -> Result<String, AppError> {
    if source.starts_with("http://") || source.starts_with("https://") {
        let url = Url::parse(source)
            .map_err(|_| http_error(StatusCode::BAD_REQUEST, "无法识别 Bilibili 输入。"))?;
        let hostname = url.host_str().unwrap_or_default().to_lowercase();
        if !hostname.ends_with("bilibili.com") {
            return Err(http_error(
                StatusCode::BAD_REQUEST,
                "当前只支持 bilibili.com 视频页。",
            ));
        }
        return Ok(url.to_string());
    }

    if source.to_ascii_lowercase().starts_with("bv") || is_av_id(source) {
        return Ok(format!("https://www.bilibili.com/video/{source}/"));
    }

    Err(http_error(
        StatusCode::BAD_REQUEST,
        "无法识别 Bilibili 输入。请提供完整视频链接、BV 号或 AV 号。",
    ))
}

fn to_youtube_video_page_url(source: &str) -> Result<String, AppError> {
    if is_youtube_id(source) {
        return Ok(format!("https://www.youtube.com/watch?v={source}"));
    }

    let url = Url::parse(source)
        .map_err(|_| http_error(StatusCode::BAD_REQUEST, "无法识别 YouTube 视频 ID。"))?;
    let hostname = url.host_str().unwrap_or_default().to_lowercase();

    if hostname == "youtu.be" {
        let video_id = url
            .path()
            .trim_start_matches('/')
            .split('/')
            .next()
            .unwrap_or_default();
        if !is_youtube_id(video_id) {
            return Err(http_error(
                StatusCode::BAD_REQUEST,
                "无法识别 YouTube 视频 ID。",
            ));
        }
        return Ok(format!("https://www.youtube.com/watch?v={video_id}"));
    }

    if !hostname.ends_with("youtube.com") {
        return Err(http_error(
            StatusCode::BAD_REQUEST,
            "当前只支持 youtube.com / youtu.be 视频页。",
        ));
    }

    if url.path() == "/watch" {
        let video_id = url
            .query_pairs()
            .find(|(key, _)| key == "v")
            .map(|(_, value)| value.to_string())
            .unwrap_or_default();
        if !is_youtube_id(&video_id) {
            return Err(http_error(
                StatusCode::BAD_REQUEST,
                "YouTube 链接缺少有效的视频 ID。",
            ));
        }
        return Ok(format!("https://www.youtube.com/watch?v={video_id}"));
    }

    if let Some(video_id) = url
        .path()
        .strip_prefix("/shorts/")
        .and_then(|rest| rest.split('/').next())
    {
        if !is_youtube_id(video_id) {
            return Err(http_error(
                StatusCode::BAD_REQUEST,
                "YouTube Shorts 链接缺少有效的视频 ID。",
            ));
        }
        return Ok(format!("https://www.youtube.com/watch?v={video_id}"));
    }

    Err(http_error(
        StatusCode::BAD_REQUEST,
        "暂时只支持 YouTube watch 和 shorts 链接。",
    ))
}

async fn resolve_bilibili_video(
    state: &AppState,
    page_url: &str,
    cookie: Option<&str>,
) -> Result<Value, AppError> {
    let response = state
        .client
        .get(page_url)
        .headers(build_page_headers("bilibili", cookie))
        .send()
        .await
        .map_err(reqwest_error)?;

    if !response.status().is_success() {
        return Err(http_error(
            status_from_u16(response.status().as_u16()),
            format!("抓取页面失败: HTTP {}", response.status().as_u16()),
        ));
    }

    let html = response.text().await.map_err(reqwest_error)?;
    let initial_state = parse_assigned_object(&html, "window.__INITIAL_STATE__")?;
    let video_data = initial_state
        .get("videoData")
        .cloned()
        .unwrap_or(Value::Null);
    let playinfo = match parse_assigned_object(&html, "window.__playinfo__") {
        Ok(value) => value,
        Err(_) => {
            fetch_bilibili_playinfo(state, page_url, cookie, &initial_state, &video_data).await?
        }
    };
    let dash = playinfo
        .get("data")
        .and_then(|value| value.get("dash"))
        .cloned()
        .unwrap_or(Value::Null);

    if video_data.is_null() || dash.is_null() {
        return Err(http_error(
            StatusCode::BAD_GATEWAY,
            "页面里没有找到可用的播放信息，可能需要登录或该视频不支持网页 DASH。",
        ));
    }

    let safe_title = sanitize_file_name(string_or(
        value_string(&video_data["title"]),
        value_string(&initial_state["bvid"]),
        "bilibili-video",
    ));
    let bvid = value_string(&video_data["bvid"]).or_else(|| value_string(&initial_state["bvid"]));
    let cid = value_u64(&video_data["cid"]).or_else(|| value_u64(&initial_state["cid"]));

    let default_audio = dash
        .get("audio")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .cloned();
    let default_audio_remote = default_audio.as_ref().and_then(stream_remote_url);

    let video_streams = dash
        .get("video")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(index, stream)| {
            map_bilibili_stream(
                "video",
                &stream,
                index,
                &safe_title,
                bvid.clone(),
                cid,
                default_audio.as_ref(),
            )
        })
        .collect::<Vec<_>>();
    let audio_streams = dash
        .get("audio")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(index, stream)| {
            map_bilibili_stream(
                "audio",
                &stream,
                index,
                &safe_title,
                bvid.clone(),
                cid,
                None,
            )
        })
        .collect::<Vec<_>>();

    let sized_video_streams = attach_stream_sizes(
        state,
        "bilibili",
        video_streams,
        default_audio_remote.as_deref(),
    )
    .await?;
    let sized_audio_streams = attach_stream_sizes(state, "bilibili", audio_streams, None).await?;

    Ok(json!({
        "platform": "bilibili",
        "source": {
            "pageUrl": page_url,
            "bvid": bvid,
            "aid": value_u64(&video_data["aid"]).or_else(|| value_u64(&initial_state["aid"])),
            "cid": cid
        },
        "metadata": {
            "title": value_string(&video_data["title"]),
            "owner": value_string(&video_data["owner"]["name"]),
            "ownerLabel": "UP 主",
            "duration": value_u64(&video_data["duration"]).unwrap_or(0),
            "cover": absolutize_cover(value_string(&video_data["pic"])),
            "description": flatten_description(video_data.get("desc_v2")),
            "stats": video_data.get("stat").cloned().unwrap_or_else(|| json!({})),
            "pages": video_data.get("pages").and_then(Value::as_array).cloned().unwrap_or_default().into_iter().map(|page| {
                json!({
                    "cid": value_u64(&page["cid"]),
                    "page": value_u64(&page["page"]),
                    "part": value_string(&page["part"]),
                    "duration": value_u64(&page["duration"])
                })
            }).collect::<Vec<_>>()
        },
        "qualities": {
            "current": value_u64(&playinfo["data"]["quality"]),
            "accepted": zip_qualities(
                playinfo["data"]["accept_quality"].as_array().cloned().unwrap_or_default(),
                playinfo["data"]["accept_description"].as_array().cloned().unwrap_or_default()
            )
        },
        "videoStreams": sized_video_streams,
        "audioStreams": sized_audio_streams,
        "subtitles": video_data["subtitle"]["list"].as_array().cloned().unwrap_or_default().into_iter().map(|item| {
            json!({
                "id": value_string(&item["id_str"]).or_else(|| value_string(&item["id"])),
                "language": value_string(&item["lan"]),
                "languageLabel": value_string(&item["lan_doc"]),
                "subtitleUrl": value_string(&item["subtitle_url"])
            })
        }).collect::<Vec<_>>(),
        "notes": [
            "匿名抓取通常只有基础清晰度。",
            "同步浏览器 Cookie 后，可按当前登录态解析更高画质。"
        ],
        "raw": {
            "format": value_string(&playinfo["data"]["format"]),
            "type": value_string(&playinfo["data"]["type"]),
            "timelength": value_u64(&playinfo["data"]["timelength"])
        }
    }))
}

async fn fetch_bilibili_playinfo(
    state: &AppState,
    page_url: &str,
    cookie: Option<&str>,
    initial_state: &Value,
    video_data: &Value,
) -> Result<Value, AppError> {
    let bvid = value_string(&video_data["bvid"])
        .or_else(|| value_string(&initial_state["bvid"]))
        .ok_or_else(|| http_error(StatusCode::BAD_GATEWAY, "页面里没有找到 Bilibili bvid"))?;
    let cid = value_u64(&video_data["cid"])
        .or_else(|| {
            video_data["pages"]
                .as_array()
                .and_then(|pages| pages.first())
                .and_then(|page| value_u64(&page["cid"]))
        })
        .or_else(|| value_u64(&initial_state["cid"]))
        .ok_or_else(|| http_error(StatusCode::BAD_GATEWAY, "页面里没有找到 Bilibili cid"))?;

    let mut api_url = Url::parse("https://api.bilibili.com/x/player/playurl")
        .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    api_url
        .query_pairs_mut()
        .append_pair("bvid", &bvid)
        .append_pair("cid", &cid.to_string())
        .append_pair("qn", "127")
        .append_pair("fnval", "4048")
        .append_pair("fourk", "1");

    let mut headers = build_page_headers("bilibili", cookie);
    headers.insert(
        header::REFERER,
        HeaderValue::from_str(page_url)
            .unwrap_or_else(|_| HeaderValue::from_static("https://www.bilibili.com/")),
    );

    let response = state
        .client
        .get(api_url)
        .headers(headers)
        .send()
        .await
        .map_err(reqwest_error)?;

    if !response.status().is_success() {
        return Err(http_error(
            status_from_u16(response.status().as_u16()),
            format!("抓取播放信息失败: HTTP {}", response.status().as_u16()),
        ));
    }

    let playinfo = response.json::<Value>().await.map_err(reqwest_error)?;
    if value_i64(&playinfo["code"]).unwrap_or(-1) != 0 {
        return Err(http_error(
            StatusCode::BAD_GATEWAY,
            value_string(&playinfo["message"]).unwrap_or_else(|| "抓取播放信息失败".to_string()),
        ));
    }

    Ok(playinfo)
}

async fn resolve_youtube_video(
    state: &AppState,
    page_url: &str,
    cookie: Option<&str>,
) -> Result<Value, AppError> {
    let response = state
        .client
        .get(page_url)
        .headers(build_page_headers("youtube", cookie))
        .send()
        .await
        .map_err(reqwest_error)?;

    if !response.status().is_success() {
        return Err(http_error(
            status_from_u16(response.status().as_u16()),
            format!("抓取页面失败: HTTP {}", response.status().as_u16()),
        ));
    }

    let html = response.text().await.map_err(reqwest_error)?;
    let player_response = parse_youtube_player_response(&html)?;
    let video_details = player_response
        .get("videoDetails")
        .cloned()
        .unwrap_or(Value::Null);
    let streaming_data = player_response
        .get("streamingData")
        .cloned()
        .unwrap_or(Value::Null);
    if video_details.is_null() || streaming_data.is_null() {
        return Err(http_error(
            StatusCode::BAD_GATEWAY,
            "页面里没有找到 YouTube 播放信息，可能需要登录、年龄验证，或页面结构已变化。",
        ));
    }

    let safe_title = sanitize_file_name(string_or(
        value_string(&video_details["title"]),
        value_string(&video_details["videoId"]),
        "youtube-video",
    ));

    let mut all_formats = Vec::new();
    all_formats.extend(
        streaming_data["formats"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
    );
    all_formats.extend(
        streaming_data["adaptiveFormats"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
    );

    let resolved_formats = all_formats
        .into_iter()
        .enumerate()
        .filter_map(|(index, stream)| {
            map_youtube_stream(
                &stream,
                index,
                &safe_title,
                value_string(&video_details["videoId"]),
            )
        })
        .collect::<Vec<_>>();

    if resolved_formats.is_empty() {
        return Err(http_error(
            StatusCode::BAD_GATEWAY,
            "没有拿到可直接下载的 YouTube 流，当前视频可能需要额外签名解密。",
        ));
    }

    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    for stream in resolved_formats {
        if stream["kind"] == "video" {
            video_streams.push(stream);
        } else {
            audio_streams.push(stream);
        }
    }

    let default_audio_remote = audio_streams
        .first()
        .and_then(|stream| value_string(&stream["remote"]));
    for stream in &mut video_streams {
        if value_bool(&stream["hasAudio"]) {
            stream["mergedDownloadUrl"] = stream["downloadUrl"].clone();
            stream["mergedSizeBytes"] = stream["sizeBytes"].clone();
            stream["mergedSizeLabel"] = stream["sizeLabelExact"].clone();
        }
    }

    let sized_video_streams = attach_stream_sizes(
        state,
        "youtube",
        video_streams,
        default_audio_remote.as_deref(),
    )
    .await?;
    let sized_audio_streams = attach_stream_sizes(state, "youtube", audio_streams, None).await?;

    Ok(json!({
        "platform": "youtube",
        "source": {
            "pageUrl": page_url,
            "videoId": value_string(&video_details["videoId"])
        },
        "metadata": {
            "title": value_string(&video_details["title"]),
            "owner": value_string(&video_details["author"]),
            "ownerLabel": "频道",
            "duration": value_u64(&video_details["lengthSeconds"]).unwrap_or(0),
            "cover": pick_youtube_thumbnail(video_details["thumbnail"]["thumbnails"].as_array()),
            "description": value_string(&video_details["shortDescription"]).unwrap_or_default(),
            "stats": {
                "view": value_u64(&video_details["viewCount"]).unwrap_or(0)
            },
            "pages": []
        },
        "qualities": {
            "current": Value::Null,
            "accepted": collect_youtube_qualities(&sized_video_streams)
        },
        "videoStreams": sized_video_streams,
        "audioStreams": sized_audio_streams,
        "subtitles": collect_youtube_subtitles(&player_response),
        "notes": [
            "部分 YouTube 流需要额外签名解密，当前仅展示页面里已经给出直链的流。",
            "如果视频流本身已包含音频，下载 MP4 会直接指向原始文件。"
        ],
        "raw": {
            "isLive": value_bool(&video_details["isLiveContent"]),
            "expiresInSeconds": value_u64(&streaming_data["expiresInSeconds"])
        }
    }))
}

async fn attach_stream_sizes(
    state: &AppState,
    platform: &str,
    streams: Vec<Value>,
    merge_audio_remote: Option<&str>,
) -> Result<Vec<Value>, AppError> {
    let mut output = Vec::with_capacity(streams.len());
    for mut stream in streams {
        let size_bytes = value_u64(&stream["sizeBytes"]).or(fetch_content_length(
            state,
            platform,
            value_string(&stream["remote"]).as_deref(),
        )
        .await?);
        let merged_size_bytes = if stream["kind"] == "video" && !value_bool(&stream["hasAudio"]) {
            if let (Some(left), Some(right)) = (
                size_bytes,
                fetch_content_length(state, platform, merge_audio_remote).await?,
            ) {
                Some(left + right)
            } else {
                value_u64(&stream["mergedSizeBytes"])
            }
        } else {
            value_u64(&stream["mergedSizeBytes"])
        };

        stream["sizeBytes"] = size_bytes.map(Value::from).unwrap_or(Value::Null);
        stream["mergedSizeBytes"] = merged_size_bytes.map(Value::from).unwrap_or(Value::Null);
        stream["sizeLabelExact"] = format_bytes(size_bytes)
            .map(Value::from)
            .unwrap_or(Value::Null);
        stream["mergedSizeLabel"] = format_bytes(merged_size_bytes)
            .map(Value::from)
            .unwrap_or(Value::Null);
        output.push(stream);
    }
    Ok(output)
}

fn map_bilibili_stream(
    kind: &str,
    stream: &Value,
    index: usize,
    safe_title: &str,
    bvid: Option<String>,
    cid: Option<u64>,
    default_audio: Option<&Value>,
) -> Value {
    let remote = stream_remote_url(stream).unwrap_or_default();
    let width = value_u64(&stream["width"]).unwrap_or(0);
    let height = value_u64(&stream["height"]).unwrap_or(0);
    let stream_id = value_u64(&stream["id"]).unwrap_or(0);
    let filename = if kind == "video" {
        sanitize_file_name(format!("{safe_title}-{width}x{height}-{stream_id}.m4s"))
    } else {
        sanitize_file_name(format!("{safe_title}-audio-{stream_id}.m4s"))
    };

    json!({
        "id": stream_id,
        "platform": "bilibili",
        "kind": kind,
        "codec": value_string(&stream["codecs"]),
        "mimeType": value_string(&stream["mimeType"]),
        "bandwidth": value_u64(&stream["bandwidth"]),
        "width": if width == 0 { Value::Null } else { Value::from(width) },
        "height": if height == 0 { Value::Null } else { Value::from(height) },
        "frameRate": value_string(&stream["frameRate"]),
        "hasAudio": false,
        "sizeLabel": if kind == "video" {
            Value::from(format!("{width} x {height}"))
        } else {
            Value::from(format!("{} kbps", value_u64(&stream["bandwidth"]).unwrap_or(0) / 1000))
        },
        "remote": remote,
        "filename": filename,
        "downloadUrl": build_download_url("bilibili", &stream_remote_url(stream).unwrap_or_default(), &filename),
        "mergedDownloadUrl": if kind == "video" {
            default_audio.and_then(stream_remote_url).map(|audio_remote| {
                Value::from(build_merged_download_url("bilibili", &stream_remote_url(stream).unwrap_or_default(), &audio_remote, &format!("{safe_title}.mp4")))
            }).unwrap_or(Value::Null)
        } else {
            Value::Null
        },
        "source": {
            "bvid": bvid,
            "cid": cid,
            "index": index
        }
    })
}

fn map_youtube_stream(
    stream: &Value,
    index: usize,
    safe_title: &str,
    video_id: Option<String>,
) -> Option<Value> {
    let remote = extract_youtube_stream_url(stream)?;
    let mime = parse_mime_type(value_string(&stream["mimeType"]).as_deref().unwrap_or(""));
    let has_video = value_u64(&stream["width"]).is_some()
        || value_u64(&stream["height"]).is_some()
        || value_string(&stream["qualityLabel"]).is_some()
        || mime.mime_type.starts_with("video/");
    let has_audio = value_string(&stream["audioQuality"]).is_some()
        || value_string(&stream["audioSampleRate"]).is_some()
        || mime.mime_type.starts_with("audio/")
        || value_string(&stream["mimeType"])
            .unwrap_or_default()
            .contains("mp4a")
        || value_string(&stream["mimeType"])
            .unwrap_or_default()
            .contains("opus");
    let kind = if has_video { "video" } else { "audio" };
    let extension = mime.extension.clone().unwrap_or_else(|| {
        if kind == "audio" {
            "m4a".into()
        } else {
            "mp4".into()
        }
    });
    let quality_part = if has_video {
        sanitize_file_name(value_string(&stream["qualityLabel"]).unwrap_or_else(|| {
            format!(
                "{}x{}",
                value_u64(&stream["width"]).unwrap_or(0),
                value_u64(&stream["height"]).unwrap_or(0)
            )
        }))
    } else {
        sanitize_file_name(value_string(&stream["audioQuality"]).unwrap_or_else(|| {
            format!("{}kbps", value_u64(&stream["bitrate"]).unwrap_or(0) / 1000)
        }))
    };
    let itag = value_u64(&stream["itag"]).unwrap_or(index as u64);
    let filename = sanitize_file_name(format!("{safe_title}-{quality_part}-{itag}.{extension}"));
    let size_bytes = parse_optional_number(value_string(&stream["contentLength"]).as_deref());

    Some(json!({
        "id": itag,
        "platform": "youtube",
        "kind": kind,
        "codec": mime.codecs,
        "mimeType": if mime.mime_type.is_empty() { value_string(&stream["mimeType"]).unwrap_or_else(|| "application/octet-stream".to_string()) } else { mime.mime_type },
        "bandwidth": value_u64(&stream["bitrate"]),
        "width": value_u64(&stream["width"]),
        "height": value_u64(&stream["height"]),
        "frameRate": value_u64(&stream["fps"]),
        "hasAudio": has_audio,
        "sizeBytes": size_bytes,
        "sizeLabel": if has_video {
            value_string(&stream["qualityLabel"]).unwrap_or_else(|| format!("{} x {}", value_u64(&stream["width"]).unwrap_or(0), value_u64(&stream["height"]).unwrap_or(0)))
        } else {
            format!("{} kbps", value_u64(&stream["bitrate"]).unwrap_or(0) / 1000)
        },
        "remote": remote,
        "filename": filename,
        "downloadUrl": build_download_url("youtube", &extract_youtube_stream_url(stream).unwrap_or_default(), &filename),
        "mergedDownloadUrl": if has_video && has_audio {
            Value::from(build_download_url("youtube", &extract_youtube_stream_url(stream).unwrap_or_default(), &format!("{safe_title}.mp4")))
        } else {
            Value::Null
        },
        "source": {
            "videoId": video_id,
            "index": index
        }
    }))
}

async fn proxy_download(
    state: &AppState,
    query: DownloadQuery,
    headers_only: bool,
) -> Result<Response, AppError> {
    let remote = query
        .remote
        .clone()
        .ok_or_else(|| http_error(StatusCode::BAD_REQUEST, "缺少 remote 参数"))?;
    let platform = normalize_platform(query.platform.as_deref())?;
    let filename = sanitize_file_name(query.filename.unwrap_or_else(|| format!("{platform}.bin")));

    let media_url = Url::parse(&remote)
        .map_err(|_| http_error(StatusCode::BAD_REQUEST, "remote 参数不是合法 URL"))?;
    ensure_allowed_media_host(&platform, media_url.host_str().unwrap_or_default())?;

    let request = if headers_only {
        state.client.head(media_url.clone())
    } else {
        state.client.get(media_url.clone())
    };
    let upstream = request
        .headers(build_media_headers(&platform))
        .send()
        .await
        .map_err(reqwest_error)?;

    if !upstream.status().is_success() && upstream.status().as_u16() != 206 {
        return Err(http_error(
            status_from_u16(upstream.status().as_u16()),
            format!("下载失败: HTTP {}", upstream.status().as_u16()),
        ));
    }

    let content_type = upstream
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let content_length = upstream
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());

    if headers_only {
        return attachment_response(&content_type, &filename, Body::empty(), content_length);
    }

    let stream = upstream.bytes_stream().map_err(std::io::Error::other);
    attachment_response(
        &content_type,
        &filename,
        Body::from_stream(stream),
        content_length,
    )
}

async fn merged_download(
    state: &AppState,
    query: MergedDownloadQuery,
    headers_only: bool,
) -> Result<Response, AppError> {
    let video_remote = query
        .video
        .clone()
        .ok_or_else(|| http_error(StatusCode::BAD_REQUEST, "缺少 video 或 audio 参数"))?;
    let audio_remote = query
        .audio
        .clone()
        .ok_or_else(|| http_error(StatusCode::BAD_REQUEST, "缺少 video 或 audio 参数"))?;
    let platform = normalize_platform(query.platform.as_deref())?;
    let filename = format!(
        "{}.mp4",
        sanitize_file_name(
            query
                .filename
                .unwrap_or_else(|| format!("{platform}-video.mp4"))
        )
        .trim_end_matches(".mp4")
    );

    if headers_only {
        return attachment_response("video/mp4", &filename, Body::empty(), None);
    }

    let work_dir = tempdir()
        .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let video_path = work_dir.path().join("video.bin");
    let audio_path = work_dir.path().join("audio.bin");
    let output_path = work_dir.path().join("output.mp4");

    tokio::try_join!(
        download_remote_file(state, &platform, &video_remote, &video_path),
        download_remote_file(state, &platform, &audio_remote, &audio_path)
    )?;
    run_ffmpeg(&video_path, &audio_path, &output_path).await?;
    let content = tokio::fs::read(output_path)
        .await
        .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    drop(work_dir);

    attachment_response("video/mp4", &filename, Body::from(content), None)
}

async fn download_remote_file(
    state: &AppState,
    platform: &str,
    remote: &str,
    file_path: &Path,
) -> Result<(), AppError> {
    let media_url =
        Url::parse(remote).map_err(|_| http_error(StatusCode::BAD_REQUEST, "媒体 URL 不合法"))?;
    ensure_allowed_media_host(platform, media_url.host_str().unwrap_or_default())?;

    let response = state
        .client
        .get(media_url)
        .headers(build_media_headers(platform))
        .send()
        .await
        .map_err(reqwest_error)?;

    if !response.status().is_success() && response.status().as_u16() != 206 {
        return Err(http_error(
            status_from_u16(response.status().as_u16()),
            format!("下载媒体失败: HTTP {}", response.status().as_u16()),
        ));
    }

    let mut file = tokio::fs::File::create(file_path)
        .await
        .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let mut stream = response.bytes_stream();
    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = stream.try_next().await.map_err(reqwest_error)? {
        file.write_all(&chunk)
            .await
            .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    }
    Ok(())
}

async fn run_ffmpeg(
    video_path: &Path,
    audio_path: &Path,
    output_path: &Path,
) -> Result<(), AppError> {
    let output = tokio::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-i",
            &video_path.to_string_lossy(),
            "-i",
            &audio_path.to_string_lossy(),
            "-c",
            "copy",
            &output_path.to_string_lossy(),
        ])
        .output()
        .await
        .map_err(|error| {
            http_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("启动 ffmpeg 失败: {error}"),
            )
        })?;

    if output.status.success() {
        Ok(())
    } else {
        Err(http_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "ffmpeg 合并失败 (exit {}): {}",
                output.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ))
    }
}

async fn fetch_content_length(
    state: &AppState,
    platform: &str,
    remote: Option<&str>,
) -> Result<Option<u64>, AppError> {
    let Some(remote) = remote else {
        return Ok(None);
    };

    let media_url = match Url::parse(remote) {
        Ok(url) => url,
        Err(_) => return Ok(None),
    };

    if ensure_allowed_media_host(platform, media_url.host_str().unwrap_or_default()).is_err() {
        return Ok(None);
    }

    let response = match state
        .client
        .head(media_url)
        .headers(build_media_headers(platform))
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => return Ok(None),
    };

    if !response.status().is_success() && response.status().as_u16() != 206 {
        return Ok(None);
    }

    Ok(response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok()))
}

fn build_page_headers(platform: &str, cookie: Option<&str>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::USER_AGENT, HeaderValue::from_static(USER_AGENT));
    headers.insert(
        header::REFERER,
        HeaderValue::from_str(platform_referer(platform)).unwrap(),
    );
    headers.insert(
        header::ORIGIN,
        HeaderValue::from_str(platform_origin(platform)).unwrap(),
    );
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static(
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8",
        ),
    );
    headers.insert(
        header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
    );
    if let Some(cookie) = cookie.filter(|value| !value.trim().is_empty()) {
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(cookie).unwrap_or_else(|_| HeaderValue::from_static("")),
        );
    }
    headers
}

fn build_media_headers(platform: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::USER_AGENT, HeaderValue::from_static(USER_AGENT));
    headers.insert(
        header::REFERER,
        HeaderValue::from_str(platform_referer(platform)).unwrap(),
    );
    headers.insert(
        header::ORIGIN,
        HeaderValue::from_str(platform_origin(platform)).unwrap(),
    );
    headers
}

fn ensure_allowed_media_host(platform: &str, hostname: &str) -> Result<(), AppError> {
    let normalized = hostname.to_lowercase();
    let allowed = match platform {
        "bilibili" => [".bilivideo.com", ".hdslb.com"].as_slice(),
        "youtube" => [".googlevideo.com"].as_slice(),
        _ => &[],
    };
    if allowed
        .iter()
        .any(|suffix| normalized == suffix.trim_start_matches('.') || normalized.ends_with(suffix))
    {
        Ok(())
    } else {
        Err(http_error(
            StatusCode::BAD_REQUEST,
            format!("只允许代理 {} 媒体资源", platform_label(platform)),
        ))
    }
}

fn parse_assigned_object(html: &str, variable_name: &str) -> Result<Value, AppError> {
    let marker = format!("{variable_name}=");
    let start = html.find(&marker).ok_or_else(|| {
        http_error(
            StatusCode::BAD_GATEWAY,
            format!("页面里没有找到 {variable_name}"),
        )
    })?;
    let json_start = html[start..]
        .find('{')
        .map(|index| start + index)
        .ok_or_else(|| {
            http_error(
                StatusCode::BAD_GATEWAY,
                format!("{variable_name} 后面没有对象字面量"),
            )
        })?;
    let json_text = slice_balanced_object(html, json_start)?;
    serde_json::from_str(&json_text).map_err(|_| {
        http_error(
            StatusCode::BAD_GATEWAY,
            format!("{variable_name} JSON 解析失败"),
        )
    })
}

fn parse_youtube_player_response(html: &str) -> Result<Value, AppError> {
    let candidate_markers = [
        "var ytInitialPlayerResponse = ",
        "ytInitialPlayerResponse = ",
        "window[\"ytInitialPlayerResponse\"] = ",
    ];

    for marker in candidate_markers {
        if let Some(start) = html.find(marker) {
            if let Some(relative) = html[start + marker.len()..].find('{') {
                let json_start = start + marker.len() + relative;
                if let Ok(json_text) = slice_balanced_object(html, json_start) {
                    if let Ok(value) = serde_json::from_str::<Value>(&json_text) {
                        return Ok(value);
                    }
                }
            }
        }
    }

    Err(http_error(
        StatusCode::BAD_GATEWAY,
        "页面里没有找到 ytInitialPlayerResponse",
    ))
}

fn slice_balanced_object(input: &str, start_index: usize) -> Result<String, AppError> {
    let bytes = input.as_bytes();
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut quote = b'"';
    let mut escaped = false;

    for index in start_index..bytes.len() {
        let ch = bytes[index];
        if in_string {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == b'\\' {
                escaped = true;
                continue;
            }
            if ch == quote {
                in_string = false;
            }
            continue;
        }

        if ch == b'"' || ch == b'\'' {
            in_string = true;
            quote = ch;
            continue;
        }

        if ch == b'{' {
            depth += 1;
        } else if ch == b'}' {
            depth -= 1;
            if depth == 0 {
                return Ok(input[start_index..=index].to_string());
            }
        }
    }

    Err(http_error(StatusCode::BAD_GATEWAY, "对象字面量解析失败"))
}

fn stream_remote_url(stream: &Value) -> Option<String> {
    value_string(&stream["baseUrl"])
        .or_else(|| value_string(&stream["base_url"]))
        .or_else(|| {
            stream["backupUrl"]
                .as_array()
                .and_then(|items| items.first())
                .and_then(value_string)
        })
        .or_else(|| {
            stream["backup_url"]
                .as_array()
                .and_then(|items| items.first())
                .and_then(value_string)
        })
}

fn extract_youtube_stream_url(stream: &Value) -> Option<String> {
    if let Some(url) = value_string(&stream["url"]) {
        return Some(url);
    }

    let cipher =
        value_string(&stream["signatureCipher"]).or_else(|| value_string(&stream["cipher"]))?;
    let params = url::form_urlencoded::parse(cipher.as_bytes())
        .into_owned()
        .collect::<HashMap<String, String>>();
    let base_url = params.get("url")?.to_string();
    if let Some(signature) = params.get("sig").or_else(|| params.get("signature")) {
        let signature_name = params
            .get("sp")
            .cloned()
            .unwrap_or_else(|| "signature".to_string());
        let mut url = Url::parse(&base_url).ok()?;
        url.query_pairs_mut()
            .append_pair(&signature_name, signature);
        return Some(url.to_string());
    }
    if params.contains_key("s") {
        return None;
    }
    Some(base_url)
}

fn collect_youtube_qualities(streams: &[Value]) -> Vec<Value> {
    let mut items = streams
        .iter()
        .filter(|stream| stream["kind"] == "video")
        .cloned()
        .collect::<Vec<_>>();
    items.sort_by(sort_quality_streams);
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|stream| {
            let key =
                value_string(&stream["sizeLabel"]).unwrap_or_else(|| stream["id"].to_string());
            seen.insert(key)
        })
        .map(|stream| {
            json!({
                "id": stream["id"],
                "label": stream["sizeLabel"]
            })
        })
        .collect()
}

fn collect_youtube_subtitles(player_response: &Value) -> Vec<Value> {
    player_response["captions"]["playerCaptionsTracklistRenderer"]["captionTracks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            json!({
                "id": value_string(&item["vssId"]).or_else(|| value_string(&item["baseUrl"])).or_else(|| value_string(&item["languageCode"])),
                "language": value_string(&item["languageCode"]),
                "languageLabel": value_string(&item["name"]["simpleText"]).or_else(|| value_string(&item["languageCode"])),
                "subtitleUrl": value_string(&item["baseUrl"])
            })
        })
        .collect()
}

fn zip_qualities(ids: Vec<Value>, descriptions: Vec<Value>) -> Vec<Value> {
    ids.into_iter()
        .enumerate()
        .map(|(index, id)| {
            json!({
                "id": id,
                "label": descriptions.get(index).and_then(value_string).unwrap_or_else(|| id.to_string())
            })
        })
        .collect()
}

fn pick_youtube_thumbnail(thumbnails: Option<&Vec<Value>>) -> Option<String> {
    let thumbnails = thumbnails?;
    thumbnails
        .last()
        .and_then(value_string)
        .or_else(|| thumbnails.first().and_then(value_string))
}

fn flatten_description(desc_v2: Option<&Value>) -> String {
    desc_v2
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| value_string(&item["raw_text"]))
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string()
        })
        .unwrap_or_default()
}

fn absolutize_cover(pic: Option<String>) -> Option<String> {
    pic.map(|pic| {
        if pic.starts_with("//") {
            format!("https:{pic}")
        } else if pic.starts_with("http://") {
            pic.replacen("http://", "https://", 1)
        } else {
            pic
        }
    })
}

fn parse_mime_type(raw: &str) -> ParsedMimeType {
    let mime_type = raw.split(';').next().unwrap_or_default().trim().to_string();
    let codecs = raw
        .split("codecs=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .map(|value| value.to_string());
    let extension = mime_type
        .split('/')
        .nth(1)
        .and_then(|part| part.split(['+', ';']).next())
        .map(|value| value.to_string());
    ParsedMimeType {
        mime_type,
        codecs,
        extension,
    }
}

struct ParsedMimeType {
    mime_type: String,
    codecs: Option<String>,
    extension: Option<String>,
}

fn build_download_url(platform: &str, remote: &str, filename: &str) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("platform", platform);
    serializer.append_pair("remote", remote);
    serializer.append_pair("filename", filename);
    format!("/api/download?{}", serializer.finish())
}

fn build_merged_download_url(
    platform: &str,
    video_remote: &str,
    audio_remote: &str,
    filename: &str,
) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("platform", platform);
    serializer.append_pair("video", video_remote);
    serializer.append_pair("audio", audio_remote);
    serializer.append_pair("filename", filename);
    format!("/api/download-merged?{}", serializer.finish())
}

fn attachment_response(
    content_type: &str,
    filename: &str,
    body: Body,
    content_length: Option<u64>,
) -> Result<Response, AppError> {
    let fallback_name = ascii_fallback_file_name(filename);
    let content_disposition = format!(
        "attachment; filename=\"{fallback_name}\"; filename*=UTF-8''{}",
        urlencoding(filename)
    );

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, content_disposition)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff");

    if content_type != "video/mp4" {
        builder = builder.header("accept-ranges", "none");
    }
    if let Some(content_length) = content_length {
        builder = builder.header(header::CONTENT_LENGTH, content_length);
    }

    builder
        .body(body)
        .map_err(|error| http_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

fn resolve_public_dir(app: &AppHandle) -> Option<PathBuf> {
    let resource_public = app
        .path()
        .resolve("public", tauri::path::BaseDirectory::Resource)
        .ok();
    if let Some(path) = resource_public.filter(|path| path.exists()) {
        return Some(path);
    }

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dev_path = manifest_dir.parent()?.join("public");
    dev_path.exists().then_some(dev_path)
}

fn wait_for_health(timeout: Duration) -> bool {
    let started_at = Instant::now();
    while started_at.elapsed() < timeout {
        if server_is_healthy() {
            return true;
        }
        thread::sleep(Duration::from_millis(250));
    }
    false
}

fn server_is_healthy() -> bool {
    let Ok(mut stream) = TcpStream::connect((HOST, PORT)) else {
        return false;
    };
    let request = format!("GET /api/health HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n");
    if std::io::Write::write_all(&mut stream, request.as_bytes()).is_err() {
        return false;
    }
    let mut response = String::new();
    std::io::Read::read_to_string(&mut stream, &mut response).is_ok()
        && response.starts_with("HTTP/1.1 200")
}

fn reqwest_error(error: reqwest::Error) -> AppError {
    http_error(StatusCode::BAD_GATEWAY, error.to_string())
}

fn http_error(status: StatusCode, message: impl Into<String>) -> AppError {
    AppError {
        status,
        message: message.into(),
    }
}

fn status_from_u16(status: u16) -> StatusCode {
    StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY)
}

fn platform_referer(platform: &str) -> &'static str {
    match platform {
        "bilibili" => "https://www.bilibili.com/",
        "youtube" => "https://www.youtube.com/",
        _ => "https://www.bilibili.com/",
    }
}

fn platform_origin(platform: &str) -> &'static str {
    match platform {
        "bilibili" => "https://www.bilibili.com",
        "youtube" => "https://www.youtube.com",
        _ => "https://www.bilibili.com",
    }
}

fn platform_label(platform: &str) -> &'static str {
    match platform {
        "bilibili" => "Bilibili",
        "youtube" => "YouTube",
        _ => "Unknown",
    }
}

fn sanitize_file_name(value: impl Into<String>) -> String {
    value
        .into()
        .chars()
        .map(|ch| {
            if "<>:\"/\\|?*".contains(ch) || ch.is_control() {
                '-'
            } else {
                ch
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

fn ascii_fallback_file_name(name: &str) -> String {
    let ascii = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_graphic() || ch == ' ' {
                if ch == '"' || ch == '\\' {
                    '_'
                } else {
                    ch
                }
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if ascii.is_empty() {
        "download.bin".to_string()
    } else {
        ascii
    }
}

fn format_bytes(bytes: Option<u64>) -> Option<String> {
    let bytes = bytes?;
    if bytes == 0 {
        return None;
    }

    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit_index = 0_usize;

    while size >= 1024.0 && unit_index < units.len() - 1 {
        size /= 1024.0;
        unit_index += 1;
    }

    let digits = if size >= 100.0 || unit_index == 0 {
        0
    } else if size >= 10.0 {
        1
    } else {
        2
    };

    Some(format!("{size:.digits$} {}", units[unit_index]))
}

fn urlencoding(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn value_string(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        Some(text.to_string())
    } else if let Some(number) = value.as_u64() {
        Some(number.to_string())
    } else if let Some(number) = value.as_i64() {
        Some(number.to_string())
    } else {
        None
    }
}

fn value_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse::<u64>().ok()))
}

fn value_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))
}

fn value_bool(value: &Value) -> bool {
    value.as_bool().unwrap_or(false)
}

fn parse_optional_number(value: Option<&str>) -> Option<u64> {
    value
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|value| *value > 0)
}

fn string_or(first: Option<String>, second: Option<String>, fallback: &str) -> String {
    first.or(second).unwrap_or_else(|| fallback.to_string())
}

fn is_youtube_id(value: &str) -> bool {
    value.len() == 11
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn is_av_id(value: &str) -> bool {
    let lowered = value.to_ascii_lowercase();
    lowered.starts_with("av") && lowered[2..].chars().all(|ch| ch.is_ascii_digit())
}

fn sort_quality_streams(left: &Value, right: &Value) -> std::cmp::Ordering {
    let left_pixels =
        value_u64(&left["height"]).unwrap_or(0) * value_u64(&left["width"]).unwrap_or(0);
    let right_pixels =
        value_u64(&right["height"]).unwrap_or(0) * value_u64(&right["width"]).unwrap_or(0);
    right_pixels.cmp(&left_pixels).then_with(|| {
        value_u64(&right["bandwidth"])
            .unwrap_or(value_u64(&right["id"]).unwrap_or(0))
            .cmp(&value_u64(&left["bandwidth"]).unwrap_or(value_u64(&left["id"]).unwrap_or(0)))
    })
}

fn chrono_like_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("{now}")
}

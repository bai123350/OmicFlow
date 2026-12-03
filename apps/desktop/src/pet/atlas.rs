//! One user-imported, verified atlas. The companion can only read its selected bitmap.
use super::{PetHost, Settings, LABEL, SECTION};
use crate::storage::{chat::ChatStore, research_settings};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Cursor;
use tauri::{
    ipc::{InvokeBody, Request, Response},
    AppHandle, Manager, WebviewWindow,
};

const WIDTH: u32 = 1536;
const HEIGHT: u32 = 2288;
const MAX_PNG: usize = 16 * 1024 * 1024;
const TABLE: &str = "CREATE TABLE IF NOT EXISTS desktop_pet_atlas (
 id INTEGER PRIMARY KEY CHECK(id=1), name TEXT NOT NULL, digest BLOB NOT NULL, png BLOB NOT NULL
)";

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Skin {
    #[default]
    Builtin,
    Imported,
}

fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(TABLE).map_err(|e| e.to_string())
}
pub(super) fn name(conn: &Connection) -> Result<Option<String>, String> {
    init(conn)?;
    conn.query_row("SELECT name FROM desktop_pet_atlas WHERE id=1", [], |r| {
        r.get(0)
    })
    .optional()
    .map_err(|e| e.to_string())
}

fn validate_png(bytes: &[u8]) -> Result<(), String> {
    let invalid = || "宠物图集必须是完整的 1536×2288 静态 PNG。".to_owned();
    if bytes.len() > MAX_PNG {
        return Err("宠物图集超过 16 MiB。".into());
    }
    if !bytes.ends_with(&[0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130]) {
        return Err(invalid());
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: 32 * 1024 * 1024,
        },
    );
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().map_err(|_| invalid())?;
    let info = reader.info();
    if (info.width, info.height) != (WIDTH, HEIGHT)
        || info.animation_control.is_some()
        || info.bit_depth != png::BitDepth::Eight
        || !matches!(info.color_type, png::ColorType::Rgba | png::ColorType::Rgb)
    {
        return Err(invalid());
    }
    let length = reader
        .output_buffer_size()
        .filter(|n| *n <= (WIDTH * HEIGHT * 4) as usize)
        .ok_or_else(invalid)?;
    let mut pixels = vec![0; length];
    reader.next_frame(&mut pixels).map_err(|_| invalid())?;
    reader.finish().map_err(|_| invalid())?;
    Ok(())
}

fn replace(conn: &Connection, name: &str, bytes: &[u8]) -> Result<(), String> {
    validate_png(bytes)?;
    init(conn)?;
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    conn.execute(
        "INSERT INTO desktop_pet_atlas(id,name,digest,png) VALUES(1,?1,?2,?3)
    ON CONFLICT(id) DO UPDATE SET name=excluded.name,digest=excluded.digest,png=excluded.png",
        params![name, digest.as_slice(), bytes],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn verified_data(conn: &Connection) -> Result<Vec<u8>, String> {
    init(conn)?;
    let row: Option<(Vec<u8>, Vec<u8>)> = conn
        .query_row(
            "SELECT digest,png FROM desktop_pet_atlas WHERE id=1 AND length(png)<=?1",
            [MAX_PNG],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let (digest, png) = row.ok_or("请先导入有效的宠物图集。")?;
    let actual: [u8; 32] = Sha256::digest(&png).into();
    if digest != actual {
        return Err("图集完整性检查失败，请重新导入。".into());
    }
    Ok(png)
}

pub(super) fn refresh(app: &AppHandle) {
    if let Some(pet) = app.get_webview_window(LABEL) {
        let _ = pet.eval("window.OmicPet?.reloadSkin()");
    }
}

#[tauri::command]
pub(crate) async fn import_pet_atlas(
    window: WebviewWindow,
    store: tauri::State<'_, ChatStore>,
    request: Request<'_>,
) -> Result<String, String> {
    if window.label() != "main" {
        return Err("请从主窗口导入宠物。".into());
    }
    let InvokeBody::Raw(body) = request.body() else {
        return Err("缺少宠物图集数据。".into());
    };
    if body.len() < 3 || body.len() > MAX_PNG + 258 {
        return Err("宠物图集大小无效。".into());
    }
    let len = usize::from(u16::from_le_bytes([body[0], body[1]]));
    if len == 0 || len > 256 || body.len() <= 2 + len {
        return Err("宠物名称无效。".into());
    }
    let name = std::str::from_utf8(&body[2..2 + len])
        .map_err(|_| "宠物名称无效。")?
        .trim()
        .to_owned();
    if name.is_empty()
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
        || crate::models::contains_provider_key(&name)
    {
        return Err("请输入 1–80 个字符的宠物名称。".into());
    }
    let bytes = body[2 + len..].to_vec();
    let display = name.clone();
    let host = window.state::<PetHost>();
    let _guard = host.changes.lock().await;
    let selected = store
        .run(move |conn| {
            let settings = research_settings::read::<Settings>(&conn, SECTION)?;
            replace(&conn, &display, &bytes)?;
            Ok(settings)
        })
        .await?;
    if selected.enabled && selected.skin == Skin::Imported {
        refresh(window.app_handle());
    }
    Ok(name)
}

#[tauri::command]
pub(crate) async fn read_pet_atlas(
    window: WebviewWindow,
    store: tauri::State<'_, ChatStore>,
) -> Result<Response, String> {
    if window.label() != LABEL {
        return Err("仅桌面宠物可读取当前图集。".into());
    }
    let host = window.state::<PetHost>();
    let _guard = host.changes.lock().await;
    let result = store
        .run(|mut conn| {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let settings = research_settings::read::<Settings>(&tx, SECTION)?;
            if settings.enabled && settings.skin == Skin::Imported {
                verified_data(&tx)
            } else {
                Ok(Vec::new())
            }
        })
        .await;
    match result {
        Ok(png) => Ok(Response::new(png)),
        Err(error) => {
            *host.last_error.lock().unwrap() = Some(error.clone());
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_png(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut data, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![137; (width * height * 4) as usize])
                .unwrap();
        }
        data
    }

    #[test]
    fn atlas_rejects_wrong_dimensions_truncation_and_trailing_data_without_replacing_saved_skin() {
        let db = Connection::open_in_memory().unwrap();
        let png = solid_png(WIDTH, HEIGHT);
        replace(&db, "原始", &png).unwrap();
        let mut damaged = png.clone();
        let data = damaged
            .windows(4)
            .position(|chunk| chunk == b"IDAT")
            .unwrap()
            + 4;
        damaged[data] ^= 0xff;
        for invalid in [
            solid_png(1, 1),
            damaged,
            png[..png.len() - 1].to_vec(),
            [png.as_slice(), b"tail"].concat(),
        ] {
            assert!(replace(&db, "错误", &invalid).is_err());
        }
        assert_eq!(name(&db).unwrap().as_deref(), Some("原始"));
        assert_eq!(verified_data(&db).unwrap(), png);
    }

    #[test]
    fn atlas_detects_changed_or_missing_blob_and_retains_a_single_slot() {
        let db = Connection::open_in_memory().unwrap();
        assert!(verified_data(&db).is_err());
        let png = solid_png(WIDTH, HEIGHT);
        replace(&db, "一", &png).unwrap();
        replace(&db, "二", &png).unwrap();
        assert_eq!(name(&db).unwrap().as_deref(), Some("二"));
        let count: i32 = db
            .query_row("SELECT COUNT(*) FROM desktop_pet_atlas", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        db.execute("UPDATE desktop_pet_atlas SET png=x'01'", [])
            .unwrap();
        assert!(verified_data(&db).unwrap_err().contains("完整性"));
    }
}

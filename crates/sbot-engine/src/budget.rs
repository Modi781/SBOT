//! System-prompt context budgeting with spill-to-disk continuation.
//!
//! The prompt is split into fixed-order regions (fixed, task, recent, recall,
//! reference). Each region gets a share of `context_budget_chars`. Spillable
//! regions that exceed their share keep an inline prefix and write the full
//! body to `.sbot/context/<id>.txt`; the notice lets the model continue with
//! the `read_object` tool. The fixed region never spills so the role, trust
//! and policy rules are always fully present.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// Workspace-relative directory holding spilled context objects.
pub const CONTEXT_DIR: &str = ".sbot/context";
/// Default prompt character budget (≈6k tokens).
pub const DEFAULT_CONTEXT_BUDGET_CHARS: usize = 24_000;
/// Every region gets at least this many characters, regardless of share.
const MIN_REGION_CHARS: usize = 256;
/// Characters reserved inside a spilled region for its continuation notice.
const SPILL_NOTICE_RESERVE_CHARS: usize = 240;
/// Spill ids use the first 128 bits of SHA-256, rendered as lowercase hex.
const SPILL_ID_HEX_CHARS: usize = 32;

static SPILL_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Prompt region with a fixed render order and budget share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Fixed,
    Task,
    Recent,
    Recall,
    Reference,
}

impl Region {
    /// Render order.
    pub const ALL: [Self; 5] = [
        Self::Fixed,
        Self::Task,
        Self::Recent,
        Self::Recall,
        Self::Reference,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Task => "task",
            Self::Recent => "recent",
            Self::Recall => "recall",
            Self::Reference => "reference",
        }
    }

    /// Percentage of the total character budget reserved for this region.
    pub const fn share_percent(self) -> usize {
        match self {
            Self::Fixed => 20,
            Self::Task => 10,
            Self::Recent => 15,
            Self::Recall => 30,
            Self::Reference => 25,
        }
    }

    /// Only the fixed region is guaranteed to stay inline.
    pub const fn is_spillable(self) -> bool {
        !matches!(self, Self::Fixed)
    }
}

/// One region body supplied to [`assemble`].
#[derive(Debug, Clone)]
pub struct RegionInput {
    pub region: Region,
    pub body: String,
    /// Stable ids that explain where this region came from (trigger, thread,
    /// task, run, memory, context pack...). Written next to spilled bodies so
    /// the model can walk references with `read_object`/`context.expand`.
    pub refs: Vec<String>,
}

/// Reference to the full body written under `.sbot/context`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpillRef {
    pub id: String,
    pub total_chars: usize,
    pub next_offset: u64,
    pub refs: Vec<String>,
}

/// Per-region budget outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionReport {
    pub region: Region,
    /// Character count of the original body.
    pub chars: usize,
    /// Characters of the original body rendered inline.
    pub inline_chars: usize,
    pub spill: Option<SpillRef>,
}

/// Budget outcome for a whole prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BudgetReport {
    pub regions: Vec<RegionReport>,
}

/// Render and budget the prompt regions.
///
/// Regions are emitted in [`Region::ALL`] order, skipping empty bodies. Bodies
/// within their cap are inlined whole; oversized spillable bodies keep a
/// prefix of at most `cap - 240` characters and spill the full body. The
/// returned report mirrors what was rendered so callers can log spill ids.
pub async fn assemble(
    workspace_root: &Path,
    total_chars: usize,
    regions: Vec<RegionInput>,
) -> std::io::Result<(String, BudgetReport)> {
    let mut prompt = String::new();
    let mut report = BudgetReport::default();

    for region in Region::ALL {
        let Some(input) = regions.iter().find(|input| input.region == region) else {
            continue;
        };
        if input.body.is_empty() {
            continue;
        }
        if !prompt.is_empty() {
            prompt.push_str("\n\n");
        }
        prompt.push_str(&format!("<context region=\"{}\">\n", region.label()));

        let body_chars = input.body.chars().count();
        let cap = region_cap(total_chars, region);
        let (inline, inline_chars, spill) = if !region.is_spillable() || body_chars <= cap {
            (input.body.clone(), body_chars, None)
        } else {
            let id = spill_id(&input.body);
            write_spill(workspace_root, &id, &input.body).await?;
            write_spill_refs(workspace_root, &id, body_chars, &input.refs).await?;
            let inline_chars = cap
                .saturating_sub(SPILL_NOTICE_RESERVE_CHARS)
                .min(body_chars);
            let mut inline: String = input.body.chars().take(inline_chars).collect();
            inline.push_str(&format!(
                "\n[context spilled: region={} id={} total_chars={} next_offset={}; continue with \
                 read_object id={} offset={}]",
                region.label(),
                id,
                body_chars,
                inline_chars,
                id,
                inline_chars
            ));
            let spill = SpillRef {
                id,
                total_chars: body_chars,
                next_offset: inline_chars as u64,
                refs: input.refs.clone(),
            };
            (inline, inline_chars, Some(spill))
        };

        prompt.push_str(&inline);
        prompt.push_str("\n</context>");
        report.regions.push(RegionReport {
            region,
            chars: body_chars,
            inline_chars,
            spill,
        });
    }

    Ok((prompt, report))
}

fn region_cap(total_chars: usize, region: Region) -> usize {
    (total_chars.saturating_mul(region.share_percent()) / 100).max(MIN_REGION_CHARS)
}

fn spill_id(body: &str) -> String {
    let digest = Sha256::digest(body.as_bytes());
    hex::encode(digest)[..SPILL_ID_HEX_CHARS].to_owned()
}

/// Persist the provenance sidecar next to a spilled body.
async fn write_spill_refs(
    workspace_root: &Path,
    id: &str,
    total_chars: usize,
    refs: &[String],
) -> std::io::Result<()> {
    let dir = workspace_root.join(CONTEXT_DIR);
    tokio::fs::create_dir_all(&dir).await?;
    let payload = serde_json::json!({
        "id": id,
        "total_chars": total_chars,
        "refs": refs,
    });
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    tokio::fs::write(dir.join(format!("{id}.json")), bytes).await
}

async fn write_spill(workspace_root: &Path, id: &str, body: &str) -> std::io::Result<()> {
    let dir = workspace_root.join(CONTEXT_DIR);
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join(format!("{id}.txt"));
    match tokio::fs::read(&path).await {
        Ok(existing) if existing == body.as_bytes() => return Ok(()),
        Ok(_) => tokio::fs::remove_file(&path).await?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }

    let sequence = SPILL_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{id}.{}.{sequence}.tmp", std::process::id()));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&tmp).await?;
    if let Err(err) = file.write_all(body.as_bytes()).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    file.flush().await?;
    drop(file);
    if let Err(err) = tokio::fs::rename(&tmp, &path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn input(region: Region, body: impl Into<String>) -> RegionInput {
        RegionInput {
            region,
            body: body.into(),
            refs: Vec::new(),
        }
    }

    #[tokio::test]
    async fn renders_all_five_regions_in_fixed_order() {
        let dir = TempDir::new().expect("tempdir");
        let regions = vec![
            input(Region::Reference, "REF-BODY"),
            input(Region::Recall, "RECALL-BODY"),
            input(Region::Fixed, "FIXED-BODY"),
            input(Region::Recent, "RECENT-BODY"),
            input(Region::Task, "TASK-BODY"),
        ];
        let (prompt, report) = assemble(dir.path(), 24_000, regions)
            .await
            .expect("assemble");

        let order = [
            "FIXED-BODY",
            "TASK-BODY",
            "RECENT-BODY",
            "RECALL-BODY",
            "REF-BODY",
        ];
        let mut last = 0;
        for marker in order {
            let position = prompt
                .find(marker)
                .unwrap_or_else(|| panic!("{marker} missing"));
            assert!(position >= last, "{marker} out of order");
            last = position;
        }
        let labels: Vec<&str> = report
            .regions
            .iter()
            .map(|entry| entry.region.label())
            .collect();
        assert_eq!(labels, ["fixed", "task", "recent", "recall", "reference"]);
        assert!(report.regions.iter().all(|entry| entry.spill.is_none()));
    }

    #[tokio::test]
    async fn oversized_reference_spills_full_body_and_keeps_only_prefix_inline() {
        let dir = TempDir::new().expect("tempdir");
        let body = format!("{}TAIL-MARKER-42", "A".repeat(2_000));
        let (prompt, report) = assemble(
            dir.path(),
            1_000,
            vec![input(Region::Reference, body.clone())],
        )
        .await
        .expect("assemble");

        // 25% of 1_000 = 250, floored to the 256-char minimum.
        let entry = &report.regions[0];
        assert_eq!(entry.region, Region::Reference);
        assert_eq!(entry.chars, body.chars().count());
        assert_eq!(entry.inline_chars, 256 - SPILL_NOTICE_RESERVE_CHARS);
        assert_eq!(entry.inline_chars, 16);
        let spill = entry.spill.as_ref().expect("spill");
        assert_eq!(spill.total_chars, body.chars().count());
        assert_eq!(spill.next_offset, entry.inline_chars as u64);
        assert_eq!(spill.id.len(), SPILL_ID_HEX_CHARS);
        assert!(
            spill
                .id
                .chars()
                .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
        );

        assert!(prompt.contains("[context spilled: region=reference"));
        assert!(prompt.contains(&format!("id={}", spill.id)));
        assert!(prompt.contains(&format!(
            "continue with read_object id={} offset={}",
            spill.id, entry.inline_chars
        )));
        assert!(!prompt.contains("TAIL-MARKER-42"));
        let prefix: String = body.chars().take(entry.inline_chars).collect();
        assert!(prompt.contains(&prefix));

        let spill_path = dir
            .path()
            .join(CONTEXT_DIR)
            .join(format!("{}.txt", spill.id));
        let stored = tokio::fs::read_to_string(&spill_path)
            .await
            .expect("spill file");
        assert_eq!(stored, body);
        assert!(stored.contains("TAIL-MARKER-42"));
    }

    #[tokio::test]
    async fn fixed_region_never_spills() {
        let dir = TempDir::new().expect("tempdir");
        let body = "F".repeat(2_000);
        let (prompt, report) = assemble(dir.path(), 100, vec![input(Region::Fixed, body.clone())])
            .await
            .expect("assemble");
        let entry = &report.regions[0];
        assert_eq!(entry.inline_chars, body.chars().count());
        assert!(entry.spill.is_none());
        assert!(!prompt.contains("context spilled"));
        assert_eq!(prompt.matches('F').count(), 2_000);
    }

    #[tokio::test]
    async fn empty_regions_are_skipped() {
        let dir = TempDir::new().expect("tempdir");
        let (prompt, report) = assemble(
            dir.path(),
            24_000,
            vec![
                input(Region::Fixed, ""),
                input(Region::Task, ""),
                input(Region::Reference, ""),
            ],
        )
        .await
        .expect("assemble");
        assert!(prompt.is_empty());
        assert!(report.regions.is_empty());
    }

    #[tokio::test]
    async fn spill_id_is_stable_and_file_is_reused() {
        let dir = TempDir::new().expect("tempdir");
        let body = format!("{}TAIL", "B".repeat(1_000));
        let (_, first) = assemble(
            dir.path(),
            1_000,
            vec![input(Region::Reference, body.clone())],
        )
        .await
        .expect("first assemble");
        let (_, second) = assemble(
            dir.path(),
            1_000,
            vec![input(Region::Reference, body.clone())],
        )
        .await
        .expect("second assemble");

        let first_id = &first.regions[0].spill.as_ref().expect("spill").id;
        let second_id = &second.regions[0].spill.as_ref().expect("spill").id;
        assert_eq!(first_id, second_id);

        let mut entries = tokio::fs::read_dir(dir.path().join(CONTEXT_DIR))
            .await
            .expect("read dir");
        let mut bodies = 0;
        let mut refs = 0;
        while let Some(entry) = entries.next_entry().await.expect("entry") {
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(!name.starts_with('.'));
            if name.ends_with(".txt") {
                bodies += 1;
            } else if name.ends_with(".json") {
                refs += 1;
            }
        }
        assert_eq!(bodies, 1, "stable id must reuse a single spill body");
        assert_eq!(refs, 1, "stable id must reuse a single spill sidecar");
    }
}

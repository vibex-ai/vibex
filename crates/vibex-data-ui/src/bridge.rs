//! Typed zero-copy bridge (`NshBridge`) and pure view-model snapshots for
//! `vibex-data-ui` (`CSV`, `TSV`, `SQLite`, `Parquet`).

use std::sync::Arc;

use vibex_core::{
    DataDocumentSnapshot, DataSortSpec, DataSourceFormat, DataSqlQueryResult, DataViewport,
    format_data_context_anchor,
};
use vibex_nsh_ui::{NshLocale, NshThemePalette, NshUiAppearance};

pub use vibex_nsh_ui::PtrEqArc;

pub const DATA_MIN_ZOOM: u16 = 75;
pub const DATA_MAX_ZOOM: u16 = 175;
pub const DATA_ZOOM_STEP: u16 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataViewMode {
    #[default]
    Data,
    Schema,
    Sql,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DataContentPhase {
    #[default]
    Loading,
    Ready,
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct DataSelectionStats {
    pub count: usize,
    pub numeric_count: usize,
    pub sum: Option<f64>,
    pub average: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataActiveCell {
    pub row: u64,
    pub col: usize,
    pub col_name: String,
    pub raw_value: String,
    pub is_null: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DataUiSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<NshThemePalette>,
    pub appearance: NshUiAppearance,
    pub compact_mode: bool,
    pub phase: DataContentPhase,
    pub mode: DataViewMode,
    pub sidebar_open: bool,
    pub display_title: String,
    pub relative_path: Option<String>,
    pub system_open_available: bool,
    pub busy: bool,
    pub notice: Option<String>,
    pub zoom_percent: u16,
    pub document: Option<PtrEqArc<DataDocumentSnapshot>>,
    pub viewport: Option<PtrEqArc<DataViewport>>,
    pub filter_query: String,
    pub sort: Option<DataSortSpec>,
    pub sql_query: String,
    pub sql_result: Option<PtrEqArc<DataSqlQueryResult>>,
    pub sql_error: Option<String>,
    pub sql_running: bool,
    pub selected_cell: Option<DataActiveCell>,
    /// Inclusive zero-based `(r1, c1, r2, c2)` range for quick-sum and `@path#...` quoting.
    pub selection_range: Option<(u64, usize, u64, usize)>,
    pub selection_stats: Option<DataSelectionStats>,
}

impl Default for DataUiSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            dark_mode: false,
            theme_palette: None,
            appearance: NshUiAppearance::default(),
            compact_mode: false,
            phase: DataContentPhase::Loading,
            mode: DataViewMode::Data,
            sidebar_open: false,
            display_title: String::new(),
            relative_path: None,
            system_open_available: false,
            busy: true,
            notice: None,
            zoom_percent: 100,
            document: None,
            viewport: None,
            filter_query: String::new(),
            sort: None,
            sql_query: String::new(),
            sql_result: None,
            sql_error: None,
            sql_running: false,
            selected_cell: None,
            selection_range: None,
            selection_stats: None,
        }
    }
}

impl DataUiSnapshot {
    pub fn format(&self) -> Option<DataSourceFormat> {
        self.document.as_ref().map(|d| d.format)
    }

    pub fn format_quote_anchor(&self) -> Option<String> {
        let doc = self.document.as_ref()?;
        let path = self.relative_path.as_deref().unwrap_or(&doc.path);
        let (r1, r2) = if let Some((r1, _, r2, _)) = self.selection_range {
            (r1.min(r2), r1.max(r2))
        } else if let Some(cell) = self.selected_cell.as_ref() {
            (cell.row, cell.row)
        } else if let Some(vp) = self.viewport.as_ref() {
            let start = vp.row_start;
            let end = vp
                .row_start
                .saturating_add(vp.row_count.saturating_sub(1) as u64);
            (start, end)
        } else {
            (0, 0)
        };
        Some(format_data_context_anchor(
            path,
            doc.format,
            &doc.active_relation,
            r1,
            r2,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataUiCommand {
    SetMode(DataViewMode),
    SwitchToSource,
    ToggleSidebar,
    SelectRelation(String),
    StepPage {
        forward: bool,
    },
    ApplyFilter(String),
    ToggleSortColumn(usize),
    ClearSort,
    SetDelimiter(char),
    ToggleHasHeader,
    SelectCell {
        row: u64,
        col: usize,
    },
    SelectRange {
        r1: u64,
        c1: usize,
        r2: u64,
        c2: usize,
    },
    UpdateCellValue {
        row: u64,
        col: usize,
        value: String,
    },
    Save,
    ExecuteSql(String),
    ExportCsv {
        from_sql: bool,
    },
    QuoteSelectionToChat,
    SetZoomPercent(u16),
    ResetZoom,
    OpenInSystemApp,
    RetryLoad,
    DismissNotice,
}

pub type DataBridge = vibex_nsh_ui::NshBridge<Arc<DataUiSnapshot>, DataUiCommand>;

pub const fn clamp_data_zoom(zoom: u16) -> u16 {
    if zoom < DATA_MIN_ZOOM {
        DATA_MIN_ZOOM
    } else if zoom > DATA_MAX_ZOOM {
        DATA_MAX_ZOOM
    } else {
        zoom
    }
}

/// Computes live selection statistics (`Count / Numeric / Sum / Avg / Min / Max`)
/// for an inclusive zero-based `(r1, c1, r2, c2)` range within `viewport`.
pub fn compute_viewport_selection_stats(
    vp: &DataViewport,
    r1: u64,
    c1: usize,
    r2: u64,
    c2: usize,
) -> Option<DataSelectionStats> {
    let (r_lo, r_hi) = (r1.min(r2), r1.max(r2));
    let (c_lo, c_hi) = (c1.min(c2), c1.max(c2));

    let vp_r_end = vp.row_start.saturating_add(vp.row_count as u64);
    let vp_c_end = vp.col_start.saturating_add(vp.col_count);

    let eff_r_lo = r_lo.max(vp.row_start);
    let eff_r_hi = r_hi.min(vp_r_end.saturating_sub(1));
    let eff_c_lo = c_lo.max(vp.col_start);
    let eff_c_hi = c_hi.min(vp_c_end.saturating_sub(1));

    if vp.row_count == 0 || vp.col_count == 0 || eff_r_lo > eff_r_hi || eff_c_lo > eff_c_hi {
        return None;
    }

    let mut count = 0usize;
    let mut numeric_count = 0usize;
    let mut sum = 0.0_f64;
    let mut min_v: Option<f64> = None;
    let mut max_v: Option<f64> = None;

    for abs_r in eff_r_lo..=eff_r_hi {
        let local_r = (abs_r - vp.row_start) as usize;
        let Some(row) = vp.rows.get(local_r) else {
            continue;
        };
        for abs_c in eff_c_lo..=eff_c_hi {
            let local_c = abs_c - vp.col_start;
            let Some(cell) = row.get(local_c) else {
                continue;
            };
            if cell.is_null || cell.display.trim().is_empty() {
                continue;
            }
            count += 1;
            if let Some(val) = cell.numeric_value.filter(|v| v.is_finite()) {
                numeric_count += 1;
                sum += val;
                min_v = Some(min_v.map_or(val, |m| m.min(val)));
                max_v = Some(max_v.map_or(val, |m| m.max(val)));
            }
        }
    }

    Some(DataSelectionStats {
        count,
        numeric_count,
        sum: (numeric_count > 0).then_some(sum),
        average: (numeric_count > 0).then(|| sum / (numeric_count as f64)),
        min: min_v,
        max: max_v,
    })
}

pub fn format_human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}

pub fn format_compact_number(value: f64) -> String {
    if (value - value.round()).abs() < 1e-6 && value.abs() < 1e12 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{DataCellValue, DataColumnMeta, DataColumnType, DataSessionId};

    #[test]
    fn selection_stats_aggregates_numeric_and_non_empty_cells() {
        let vp = DataViewport {
            session_id: DataSessionId("data_t".into()),
            relation: "sales".into(),
            row_start: 0,
            row_count: 3,
            col_start: 0,
            col_count: 2,
            total_rows: 3,
            total_cols: 2,
            columns: vec![
                DataColumnMeta {
                    index: 0,
                    name: "item".into(),
                    data_type: DataColumnType::Text,
                    raw_type: "TEXT".into(),
                    nullable: false,
                    primary_key: false,
                },
                DataColumnMeta {
                    index: 1,
                    name: "amount".into(),
                    data_type: DataColumnType::Float,
                    raw_type: "REAL".into(),
                    nullable: true,
                    primary_key: false,
                },
            ],
            rows: vec![
                vec![DataCellValue::text("A"), DataCellValue::float(10.0)],
                vec![DataCellValue::text("B"), DataCellValue::float(20.0)],
                vec![DataCellValue::text("C"), DataCellValue::null()],
            ],
            sort: None,
            filter: None,
            filtered_total_rows: 3,
        };

        let stats = compute_viewport_selection_stats(&vp, 0, 1, 2, 1).unwrap();
        assert_eq!(stats.count, 2);
        assert_eq!(stats.numeric_count, 2);
        assert_eq!(stats.sum, Some(30.0));
        assert_eq!(stats.average, Some(15.0));
        assert_eq!(stats.min, Some(10.0));
        assert_eq!(stats.max, Some(20.0));
    }
}

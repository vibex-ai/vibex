use vibex_core::{
    OfficeEditOperation, OfficeProposalId, OfficeProposalStatus, OfficeProposalSummary,
    OfficeVerifyReport,
};

/// In-memory staged Agent/Bot proposal retaining the validated edit batch and
/// trial-serialized preview bytes without mutating the committed document baseline.
#[derive(Debug, Clone)]
pub struct StagedOfficeProposal {
    pub summary: OfficeProposalSummary,
    pub operations: Vec<OfficeEditOperation>,
    pub proposed_bytes: Vec<u8>,
}

impl StagedOfficeProposal {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        author: String,
        note: Option<String>,
        base_version: String,
        hunks: Vec<vibex_core::OfficeProposalChangeHunk>,
        recalculated_cells: usize,
        verify_report: OfficeVerifyReport,
        operations: Vec<OfficeEditOperation>,
        proposed_bytes: Vec<u8>,
    ) -> Self {
        let proposal_id = OfficeProposalId::new();
        Self {
            summary: OfficeProposalSummary {
                proposal_id,
                author,
                note,
                status: OfficeProposalStatus::Pending,
                base_version,
                hunks,
                recalculated_cells,
                verify_report: Some(verify_report),
            },
            operations,
            proposed_bytes,
        }
    }
}

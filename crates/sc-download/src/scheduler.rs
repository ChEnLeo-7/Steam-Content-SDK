//! A deterministic, fair, bounded chunk schedule for a download plan.
//!
//! The plan's own order completes one file before starting the next, which starves every other file
//! behind the largest one. A schedule interleaves chunks round-robin across files, so every file
//! progresses and small files finish early, while a `max_in_flight` budget states how many chunks an
//! executor may keep in flight. The schedule is deterministic: the same plan and policy always
//! produce the same order.

use crate::{ChunkKey, DownloadError, DownloadPlan};
use std::collections::BTreeSet;

/// Greatest number of chunk fetches one download may keep in flight.
///
/// Each in-flight fetch owns a worker and may own a TLS connection and an encoded payload. Keeping this bound
/// in the core protects every caller, including hosts that bypass the C ABI.
pub const MAX_CHUNK_CONCURRENCY: u32 = 48;

/// Bounds and fairness for one download schedule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SchedulePolicy {
    /// How many chunks the caller may keep in flight at once.
    pub max_in_flight: u32,
    /// Whether chunks are round-robined across files instead of completing one file at a time.
    pub interleave: bool,
}

impl Default for SchedulePolicy {
    fn default() -> Self {
        Self {
            max_in_flight: 4,
            interleave: true,
        }
    }
}

impl SchedulePolicy {
    fn validate(self) -> Result<Self, DownloadError> {
        if self.max_in_flight == 0 {
            return Err(DownloadError::PlanInvalid(
                "schedule in-flight budget must be non-zero",
            ));
        }
        if self.max_in_flight > MAX_CHUNK_CONCURRENCY {
            return Err(DownloadError::BudgetExceeded {
                stage: "concurrency",
                requested: u64::from(self.max_in_flight),
                limit: u64::from(MAX_CHUNK_CONCURRENCY),
            });
        }
        Ok(self)
    }
}

/// A deterministic, fair, bounded execution order for a plan's chunks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadSchedule {
    rounds: Vec<Vec<ChunkKey>>,
    max_in_flight: u32,
}

impl DownloadSchedule {
    /// Builds a schedule for a plan.
    pub fn new(plan: &DownloadPlan, policy: SchedulePolicy) -> Result<Self, DownloadError> {
        let policy = policy.validate()?;
        let manifest = plan.manifest();
        let mut rounds: Vec<Vec<ChunkKey>> = Vec::new();
        if policy.interleave {
            let mut round = 0_u32;
            loop {
                let mut wave = Vec::new();
                for (file_index, file) in manifest.files.iter().enumerate() {
                    if file.chunks.len() <= usize::try_from(round).unwrap_or(usize::MAX) {
                        continue;
                    }
                    wave.push(ChunkKey {
                        file_index: u32::try_from(file_index)
                            .map_err(|_| DownloadError::ArithmeticOverflow)?,
                        chunk_index: round,
                    });
                }
                if wave.is_empty() {
                    break;
                }
                rounds.push(wave);
                round = round
                    .checked_add(1)
                    .ok_or(DownloadError::ArithmeticOverflow)?;
            }
        } else {
            // A single round holds the plan's own order, so a caller that does not want fairness
            // gets exactly the order the plan already publishes. The budget still bounds the wave an
            // executor starts.
            let ordered = plan.order().to_vec();
            if !ordered.is_empty() {
                rounds.push(ordered);
            }
        }

        let schedule = Self {
            rounds,
            max_in_flight: policy.max_in_flight,
        };
        schedule.validate_for(plan)?;
        Ok(schedule)
    }

    /// Returns the flattened execution order.
    pub fn order(&self) -> Vec<ChunkKey> {
        self.rounds
            .iter()
            .flat_map(|wave| wave.iter().copied())
            .collect()
    }

    /// Returns the scheduled rounds, in execution order.
    pub fn rounds(&self) -> &[Vec<ChunkKey>] {
        &self.rounds
    }

    /// Returns the number of chunks in the schedule.
    pub fn len(&self) -> usize {
        self.rounds.iter().map(Vec::len).sum()
    }

    /// Returns whether the schedule covers no chunk.
    pub fn is_empty(&self) -> bool {
        self.rounds.iter().all(Vec::is_empty)
    }

    /// Returns the number of rounds.
    pub fn round_count(&self) -> usize {
        self.rounds.len()
    }

    /// Returns the in-flight budget an executor must honor.
    pub const fn max_in_flight(&self) -> u32 {
        self.max_in_flight
    }

    /// Returns the chunks an executor would start immediately: the schedule prefix inside the budget.
    pub fn first_wave(&self) -> Vec<ChunkKey> {
        let budget = usize::try_from(self.max_in_flight).unwrap_or(usize::MAX);
        self.order().into_iter().take(budget).collect()
    }

    /// Verifies that the schedule covers exactly the plan's chunks.
    pub fn validate_for(&self, plan: &DownloadPlan) -> Result<(), DownloadError> {
        let scheduled: BTreeSet<ChunkKey> = self.order().into_iter().collect();
        if scheduled.len() != self.len() {
            return Err(DownloadError::PlanInvalid("schedule repeats a chunk"));
        }
        let planned: BTreeSet<ChunkKey> = plan.order().iter().copied().collect();
        if scheduled != planned {
            return Err(DownloadError::PlanInvalid(
                "schedule does not match the plan's chunks",
            ));
        }
        Ok(())
    }
}

impl DownloadPlan {
    /// Builds a fair, bounded schedule for this plan.
    pub fn schedule(&self, policy: SchedulePolicy) -> Result<DownloadSchedule, DownloadError> {
        DownloadSchedule::new(self, policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_depot::adler32_checksum;
    use sc_types::{
        AppId, ChunkCompression, ChunkId, DepotId, DepotManifest, ManifestChunk, ManifestFile,
        ManifestId, RelativePath,
    };

    /// Builds a plan whose files hold the requested number of four-byte chunks.
    fn plan_with_chunk_counts(counts: &[usize]) -> DownloadPlan {
        let mut next_id = 1_u8;
        let files = counts
            .iter()
            .enumerate()
            .map(|(file_index, count)| {
                let mut chunks = Vec::new();
                let mut offset = 0_u64;
                for _ in 0..*count {
                    let data = [next_id; 4];
                    chunks.push(ManifestChunk {
                        id: ChunkId::from_bytes([next_id; 20]),
                        offset,
                        compressed_size: 4,
                        uncompressed_size: 4,
                        checksum: adler32_checksum(&data),
                        compression: ChunkCompression::Stored,
                    });
                    next_id = next_id.wrapping_add(1);
                    offset += 4;
                }
                ManifestFile {
                    path: RelativePath::new(format!("file{file_index}.bin")).unwrap(),
                    size: offset,
                    flags: 0,
                    chunks,
                }
            })
            .collect();
        DownloadPlan::new(DepotManifest::new(
            AppId::new(1),
            DepotId::new(2),
            ManifestId::new(3),
            files,
        ))
        .unwrap()
    }

    #[test]
    fn an_interleaved_schedule_progresses_every_file() {
        let plan = plan_with_chunk_counts(&[3, 1, 2]);
        let schedule = plan.schedule(SchedulePolicy::default()).unwrap();
        assert_eq!(
            schedule.order(),
            vec![
                ChunkKey {
                    file_index: 0,
                    chunk_index: 0
                },
                ChunkKey {
                    file_index: 1,
                    chunk_index: 0
                },
                ChunkKey {
                    file_index: 2,
                    chunk_index: 0
                },
                ChunkKey {
                    file_index: 0,
                    chunk_index: 1
                },
                ChunkKey {
                    file_index: 2,
                    chunk_index: 1
                },
                ChunkKey {
                    file_index: 0,
                    chunk_index: 2
                },
            ]
        );
        // The small file finishes in the first round instead of waiting behind the largest one.
        assert_eq!(schedule.round_count(), 3);
        assert_eq!(schedule.rounds()[0].len(), 3);
        assert_eq!(schedule.rounds()[2].len(), 1);
        assert_eq!(schedule.len(), 6);
        schedule.validate_for(&plan).unwrap();
    }

    #[test]
    fn a_non_interleaved_schedule_keeps_the_plan_order() {
        let plan = plan_with_chunk_counts(&[2, 1]);
        let schedule = plan
            .schedule(SchedulePolicy {
                max_in_flight: 2,
                interleave: false,
            })
            .unwrap();
        assert_eq!(schedule.order(), plan.order().to_vec());
        schedule.validate_for(&plan).unwrap();
    }

    #[test]
    fn the_in_flight_budget_bounds_the_first_wave_without_changing_the_order() {
        let plan = plan_with_chunk_counts(&[3, 3]);
        for budget in [1_u32, 2, 4, MAX_CHUNK_CONCURRENCY] {
            let schedule = plan
                .schedule(SchedulePolicy {
                    max_in_flight: budget,
                    interleave: true,
                })
                .unwrap();
            assert_eq!(schedule.max_in_flight(), budget);
            assert_eq!(
                schedule.first_wave().len(),
                schedule.len().min(usize::try_from(budget).unwrap())
            );
            // The budget never reorders work.
            assert_eq!(
                schedule.order(),
                plan.schedule(SchedulePolicy::default()).unwrap().order()
            );
        }
        assert!(matches!(
            plan.schedule(SchedulePolicy {
                max_in_flight: 0,
                interleave: true
            }),
            Err(DownloadError::PlanInvalid(_))
        ));
        assert!(matches!(
            plan.schedule(SchedulePolicy {
                max_in_flight: MAX_CHUNK_CONCURRENCY + 1,
                interleave: true
            }),
            Err(DownloadError::BudgetExceeded {
                stage: "concurrency",
                requested,
                limit,
            }) if requested == u64::from(MAX_CHUNK_CONCURRENCY + 1)
                && limit == u64::from(MAX_CHUNK_CONCURRENCY)
        ));
    }

    #[test]
    fn a_schedule_from_another_plan_is_rejected() {
        let first = plan_with_chunk_counts(&[2, 2]);
        let second = plan_with_chunk_counts(&[2, 3]);
        let schedule = first.schedule(SchedulePolicy::default()).unwrap();
        assert!(matches!(
            schedule.validate_for(&second),
            Err(DownloadError::PlanInvalid(_))
        ));
    }
}

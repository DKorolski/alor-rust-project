//! One owned generation: read-only source journal + paired numerical outbox.
use super::*;
use crate::gateway_v1_shadow::{redis_source, ReaderStatus};

pub struct PairWorker {
    input: Adapter,
    model: PairDriver,
}
impl PairWorker {
    pub fn enable_as_observed_revision_audit(&mut self) -> Result<()> {
        self.model.enable_as_observed_revision_audit()
    }
    pub fn enable_independent_admission(&mut self) -> Result<()> {
        self.model.enable_independent_admission()
    }
    pub fn create(root: &Path, plan: PairPlan, admission: ModelAdmission) -> Result<Self> {
        Self::create_with_clock(root, plan, admission, || Utc::now().timestamp())
    }
    pub(crate) fn create_with_clock(
        root: &Path,
        plan: PairPlan,
        admission: ModelAdmission,
        clock: fn() -> i64,
    ) -> Result<Self> {
        // Reject an invalid grant/source before creating either owned journal.
        plan.validate()?;
        admission.validate(&plan)?;
        ensure!(
            clock() >= admission.issued_at_utc && clock() < plan.cutoff(plan.first_session),
            "V1 pair initial model admission must precede cutoff"
        );
        ensure!(
            root.is_absolute()
                && root.parent().context("V1 worker parent")?.canonicalize()?
                    == root.parent().unwrap(),
            "V1 worker canonical absolute parent"
        );
        fs::create_dir(root).context("V1 worker generation must be NEW")?;
        storage::sync_parent(root)?;
        let input = Adapter::create_with_clock(&root.join("input"), plan.reader.clone(), clock)?;
        let model = PairDriver::create_with_clock(&root.join("model"), plan, admission, clock)?;
        Ok(Self { input, model })
    }
    pub fn open(root: &Path, plan: PairPlan, admission: ModelAdmission) -> Result<Self> {
        Self::open_with_clock(root, plan, admission, || Utc::now().timestamp())
    }
    pub(crate) fn open_with_clock(
        root: &Path,
        plan: PairPlan,
        admission: ModelAdmission,
        clock: fn() -> i64,
    ) -> Result<Self> {
        plan.validate()?;
        admission.validate(&plan)?;
        ensure!(
            root.is_absolute() && root.canonicalize()? == root,
            "V1 worker canonical root"
        );
        let names: BTreeSet<_> = fs::read_dir(root)?
            .map(|e| Ok(e?.file_name()))
            .collect::<Result<_>>()?;
        ensure!(
            names
                == ["input", "model"]
                    .map(std::ffi::OsString::from)
                    .into_iter()
                    .collect(),
            "V1 worker incomplete/unknown generation files; retain for review"
        );
        let input = Adapter::open_with_clock(&root.join("input"), plan.reader.clone(), clock)?;
        let model =
            PairDriver::open_with_clock(&root.join("model"), plan, admission, &input, clock)?;
        Ok(Self { input, model })
    }
    /// False means reconnect is needed. No input/model journal is erased.
    pub async fn poll(
        &mut self,
        connection: &mut redis::aio::MultiplexedConnection,
    ) -> Result<bool> {
        match redis_source::poll(connection, &mut self.input).await {
            Ok(_) => Ok(true),
            Err(_) => {
                self.input.inputs()?; // A sticky integrity HOLD is not a transport retry.
                Ok(false)
            }
        }
    }
    pub fn transport_pause(&mut self) {
        self.input.transport_pause();
    }
    pub fn tick(&mut self) -> Result<PairStatus> {
        self.model.tick(&mut self.input)
    }
    pub fn input_status(&self) -> ReaderStatus {
        self.input.status()
    }
    pub fn status(&self) -> PairStatus {
        self.model.status()
    }
    pub fn committed_output(&self, index: u64) -> Result<PublishedOutput> {
        self.model.committed_output(index)
    }
    pub fn summaries(&self) -> &BTreeMap<NaiveDate, DaySummary> {
        self.model.summaries()
    }
}

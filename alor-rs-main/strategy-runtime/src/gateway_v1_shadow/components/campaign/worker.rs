//! Owns only a new read-only numerical generation, never source services.
use super::*;
use crate::gateway_v1_shadow::{redis_source, ReaderStatus};

pub struct Worker {
    input: Adapter,
    model: Driver,
}
impl Worker {
    pub fn enable_as_observed_revision_audit(&mut self) {
        self.model.enable_as_observed_revision_audit();
    }
    #[cfg(test)]
    pub(crate) fn qualification_contexts(
        &self,
    ) -> Option<[crate::shadow_component_context::FrozenComponents; 3]> {
        self.model.qualification_contexts()
    }
    pub fn create(root: &Path, plan: Plan, admission: Admission) -> Result<Self> {
        Self::create_with_clock(root, plan, admission, || Utc::now().timestamp())
    }
    pub(crate) fn create_with_clock(
        root: &Path,
        plan: Plan,
        admission: Admission,
        clock: fn() -> i64,
    ) -> Result<Self> {
        let cal = plan.validate()?;
        admission.validate(&plan, &cal)?;
        ensure!(
            clock() >= admission.issued_at_utc && clock() < plan.cutoff(&cal, plan.first_session),
            "IMO model create before cutoff"
        );
        ensure!(
            root.is_absolute()
                && root.parent().context("IMO worker parent")?.canonicalize()?
                    == root.parent().unwrap(),
            "IMO worker canonical absolute parent"
        );
        fs::create_dir(root).context("IMO worker generation must be NEW")?;
        storage::sync_parent(root)?;
        let input = Adapter::create_with_clock(&root.join("input"), plan.reader.clone(), clock)?;
        let model = Driver::create_with_clock(&root.join("model"), plan, admission, clock)?;
        Ok(Self { input, model })
    }
    pub fn open(root: &Path, plan: Plan, admission: Admission) -> Result<Self> {
        Self::open_with_clock(root, plan, admission, || Utc::now().timestamp())
    }
    pub(crate) fn open_with_clock(
        root: &Path,
        plan: Plan,
        admission: Admission,
        clock: fn() -> i64,
    ) -> Result<Self> {
        let cal = plan.validate()?;
        admission.validate(&plan, &cal)?;
        ensure!(
            root.is_absolute() && root.canonicalize()? == root,
            "IMO worker canonical root"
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
            "IMO unknown/incomplete worker generation"
        );
        let input = Adapter::open_with_clock(&root.join("input"), plan.reader.clone(), clock)?;
        let model = Driver::open_with_clock(&root.join("model"), plan, admission, &input, clock)?;
        Ok(Self { input, model })
    }
    pub async fn poll(
        &mut self,
        connection: &mut redis::aio::MultiplexedConnection,
    ) -> Result<bool> {
        match redis_source::poll(connection, &mut self.input).await {
            Ok(_) => Ok(true),
            Err(_) => {
                self.input.inputs()?;
                Ok(false)
            }
        }
    }
    pub fn transport_pause(&mut self) {
        self.input.transport_pause();
    }
    pub fn tick(&mut self) -> Result<Status> {
        self.model.tick(&mut self.input)
    }
    pub fn status(&self) -> Status {
        self.model.status()
    }
    pub fn input_status(&self) -> ReaderStatus {
        self.input.status()
    }
    pub fn summaries(&self) -> BTreeMap<NaiveDate, Summary> {
        self.model.summaries()
    }
    pub fn analytical_flags(&self) -> Vec<AnalyticalFlag> {
        self.model.analytical_flags()
    }
    pub fn committed_output(&self, index: u64) -> Result<PublishedOutput> {
        self.model.committed_output(index)
    }
}

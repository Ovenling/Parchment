use super::*;

impl Notebook {
    /// Exercise the same status calculation as live sync without binding a socket.
    pub(in crate::app) fn simulate_mobile_sync(&mut self, connected: bool) -> Result<()> {
        self.lan.profile = Some(Profile::new("127.0.0.1:0".parse()?, "Phone".into())?);
        self.lan.auto = true;
        self.lan.presence = Default::default();
        if connected {
            self.lan
                .presence
                .record(&[crate::model::new_id()], &self.saved, false);
        }
        Ok(())
    }
}

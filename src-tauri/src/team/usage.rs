impl super::TeamSync {
    pub(crate) fn identity_conflict(&self, account: &crate::model::Account) -> bool {
        if self.team_key().is_none() || self.publication_target(account).is_some() {
            return false;
        }
        let id = account.info.id;
        let legacy = super::secrets::remote_id(&self.config().team_id, id);
        self.links().contains_key(&id.to_string())
            || self.accounts.lock().is_ok_and(|rows| {
                rows.iter()
                    .any(|r| r.remote_id == legacy || r.previous_ids.contains(&legacy))
            })
    }

    pub(crate) fn publication_target(&self, account: &crate::model::Account) -> Option<String> {
        let id = account.info.id;
        let linked = {
            let saved = self.state.lock().ok()?;
            let link = saved.links.get(&id.to_string());
            if link.is_some_and(|l| saved.deleted.contains(&l.remote_id)) {
                return None;
            }
            link.map(|l| l.remote_id.clone())
        };
        let key = self.team_key();
        let aliases = key
            .as_ref()
            .map(|k| k.identity_candidates(account))
            .unwrap_or_default();
        let local_remote = super::secrets::remote_id(&self.config().team_id, id);
        let known = self.accounts.lock().ok()?;
        let compatible = |row: &super::AccountView| {
            key.as_ref().is_none_or(|k| {
                row.key_version.is_some_and(|v| v != k.version)
                    || row
                        .identity_key
                        .as_ref()
                        .is_none_or(|identity| aliases.contains(identity))
            })
        };
        if let Some(remote) = linked {
            return known
                .iter()
                .find(|row| row.remote_id == remote && compatible(row))
                .map(|row| row.remote_id.clone());
        }
        aliases
            .iter()
            .find_map(|alias| {
                known
                    .iter()
                    .find(|a| a.identity_key.as_ref() == Some(alias))
                    .map(|a| a.remote_id.clone())
            })
            .or_else(|| {
                known
                    .iter()
                    .find(|row| {
                        compatible(row)
                            && (row.remote_id == local_remote
                                || row.previous_ids.contains(&local_remote))
                    })
                    .map(|row| row.remote_id.clone())
            })
    }
}

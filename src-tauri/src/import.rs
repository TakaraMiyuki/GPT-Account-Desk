use crate::model::{self, Account, AccountInput, Availability, Plan, Rebind, TwoFactor};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Serialize)]
pub struct Issue {
    pub line: usize,
    pub reason: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BatchOptions {
    pub start_number: String,
    pub end_number: String,
    pub subscription_purchase_date: String,
}

fn clean_number_bound(raw: &str) -> String {
    let ascii: String = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, '\u{feff}' | '\u{200b}'..='\u{200d}' | '\u{2060}'))
        .map(|c| match c {
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap_or(c),
            '－' => '-',
            _ => c,
        })
        .collect();
    let trimmed = ascii.trim();
    let stripped = if trimmed
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("gpt-"))
    {
        &trimmed[4..]
    } else if trimmed
        .get(..3)
        .is_some_and(|p| p.eq_ignore_ascii_case("gpt"))
        && trimmed[3..].bytes().all(|b| b.is_ascii_digit())
    {
        &trimmed[3..]
    } else {
        trimmed.trim_start_matches('#')
    };
    stripped.trim().to_owned()
}

impl BatchOptions {
    fn number_range(&self) -> Result<Option<RangeInclusive<u64>>, String> {
        let start = clean_number_bound(&self.start_number);
        let end = clean_number_bound(&self.end_number);
        if start.is_empty() && end.is_empty() {
            return Ok(None);
        }
        if start.is_empty() {
            return Err("请同时填写起始编号和结束编号。".into());
        }
        let parse = |value: &str| {
            value
                .parse::<u32>()
                .ok()
                .filter(|_| value.bytes().all(|byte| byte.is_ascii_digit()))
                .filter(|number| *number > 0)
                .map(u64::from)
                .ok_or("编号必须为 1 到 4294967295 之间的整数。")
        };
        let start = parse(&start)?;
        let end = if end.is_empty() {
            u64::MAX
        } else {
            parse(&end)?
        };
        if start > end {
            return Err("结束编号不能小于起始编号。".into());
        }
        Ok(Some(start..=end))
    }
}

pub fn plan(
    input: &str,
    existing: &[Account],
    options: &BatchOptions,
) -> Result<(Vec<Account>, Vec<Issue>), String> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let non_empty_lines = input.lines().filter(|line| !line.trim().is_empty()).count();
    if input.len() > 512 * 1024 || non_empty_lines > 1000 {
        return Err("一次最多导入 1000 行，且文本不能超过 512 KB。".into());
    }
    let mut emails: HashSet<_> = existing
        .iter()
        .map(|row| row.info.email.to_lowercase())
        .collect();
    let mut accounts = Vec::new();
    let mut issues = Vec::new();
    for (index, raw_line) in input.lines().enumerate() {
        let line = raw_line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() {
            continue;
        }
        let create = (|| {
            let (email, fields) = line
                .split_once("----")
                .ok_or("需要三个字段，使用四个半角连字符分隔。")?;
            let (password, seed) = fields.rsplit_once("----").unwrap_or((fields, ""));
            let email = model::clean_email(email);
            if !model::validate_email(&email) {
                return Err("邮箱格式无效。".into());
            }
            if emails.contains(&email.to_lowercase()) {
                return Err("邮箱已存在，已跳过。".into());
            }
            if password.is_empty() {
                return Err("密码字段为空。".into());
            }
            let seed = seed.trim();
            let seed = if seed
                .get(..10)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("otpauth://"))
            {
                parse_authenticator_uri(seed)?
            } else {
                Zeroizing::new(seed.to_owned())
            };
            let row = AccountInput {
                id: None,
                // Allocate the final number after all importable rows are known.
                number: "GPT-001".into(),
                email: email.clone(),
                previous_email: String::new(),
                plan: Plan::Unknown,
                availability: Availability::Unchecked,
                freeze_until: None,
                rebind: Rebind::Unchanged,
                rebind_date: String::new(),
                subscription_purchase_date: String::new(),
                subscription_purchase_time: String::new(),
                two_factor: TwoFactor::Unknown,
                notes: String::new(),
                tags: Vec::new(),
                verified_at: None,
                password: Some(Zeroizing::new(password.to_owned())),
                totp: Some(seed),
            }
            .into_account(None)?;
            emails.insert(email.to_lowercase());
            Ok(row)
        })();
        match create {
            Ok(row) => accounts.push(row),
            Err(reason) => issues.push(Issue {
                line: index + 1,
                reason,
            }),
        }
    }
    apply_batch(accounts.iter_mut(), existing.iter(), options, true)?;
    Ok((accounts, issues))
}

pub fn update_batch(
    accounts: &mut [Account],
    ids: &[Uuid],
    options: &BatchOptions,
) -> Result<(), String> {
    if ids.is_empty() || ids.len() > 1000 {
        return Err("请选择本次导入的账号。".into());
    }
    let positions: HashMap<_, _> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| (*id, index))
        .collect();
    if positions.len() != ids.len() {
        return Err("本次导入的账号列表包含重复记录。".into());
    }
    let (mut selected, existing): (Vec<_>, Vec<_>) = accounts
        .iter_mut()
        .partition(|row| positions.contains_key(&row.info.id));
    if selected.len() != ids.len() {
        return Err("本次导入的账号已变化，请关闭窗口后重试。".into());
    }
    selected.sort_unstable_by_key(|row| positions[&row.info.id]);
    apply_batch(
        selected.into_iter(),
        existing.into_iter().map(|row| &*row),
        options,
        false,
    )
}

fn apply_batch<'a>(
    rows: impl ExactSizeIterator<Item = &'a mut Account>,
    existing: impl Iterator<Item = &'a Account>,
    options: &BatchOptions,
    assign_default_numbers: bool,
) -> Result<(), String> {
    let date = model::normalize_date(&options.subscription_purchase_date);
    if !model::valid_date(&date) {
        return Err("请检查订阅购买日。".into());
    }
    let range = options.number_range()?;
    let numbers = if range.is_some() || assign_default_numbers {
        let occupied: HashSet<_> = existing
            .map(|row| row.info.number.to_ascii_uppercase())
            .collect();
        let numbers: Vec<_> = range
            .unwrap_or(1..=u64::MAX)
            .map(|number| format!("GPT-{number:03}"))
            .filter(|number| !occupied.contains(number))
            .take(rows.len())
            .collect();
        if numbers.len() < rows.len() {
            return Err(format!(
                "该范围内有 {} 个可用编号，本次需要 {} 个。请扩大编号范围。",
                numbers.len(),
                rows.len()
            ));
        }
        numbers
    } else {
        Vec::new()
    };
    let time = model::now();
    for (index, row) in rows.enumerate() {
        let mut changed = false;
        if let Some(number) = numbers
            .get(index)
            .filter(|number| **number != row.info.number)
        {
            row.info.number.clone_from(number);
            changed = true;
        }
        if !date.is_empty() && row.info.subscription_purchase_date != date {
            row.info.subscription_purchase_date.clone_from(&date);
            row.info.subscription_purchase_time.clear();
            changed = true;
        }
        if changed {
            row.info.updated_at = time;
        }
    }
    Ok(())
}

pub(crate) fn parse_authenticator_uri(input: &str) -> Result<Zeroizing<String>, String> {
    let uri = url::Url::parse(input.trim()).map_err(|_| "2FA 链接的格式无效。")?;
    if !uri
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case("totp"))
    {
        return Err("只支持 TOTP 验证器链接。".into());
    }
    let mut secret: Option<Zeroizing<String>> = None;
    for (key, value) in uri.query_pairs() {
        let val = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "secret" => match &secret {
                None => secret = Some(Zeroizing::new(val.to_owned())),
                Some(existing) if existing.eq_ignore_ascii_case(val) => {}
                Some(_) => return Err("2FA 链接包含重复密钥。".into()),
            },
            "algorithm" if !val.is_empty() && !val.eq_ignore_ascii_case("SHA1") => {
                return Err("只支持 SHA1 验证器。".into())
            }
            "digits" if !val.is_empty() && val != "6" => return Err("只支持六位验证码。".into()),
            "period" if !val.is_empty() && val != "30" => {
                return Err("只支持 30 秒更新的验证码。".into())
            }
            _ => {}
        }
    }
    secret
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "2FA 链接缺少密钥。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_without_overwriting_and_never_echoes_secrets_in_errors() {
        let raw = "one@example.com----long----secret----JBSWY3DPEHPK3PXP\r\nONE@example.com----duplicate----\ninvalid----extra----\ntwo@example.com----key----otpauth://totp/sample?secret=JBSWY3DPEHPK3PXP\nthree@example.com----another----";
        let options = BatchOptions::default();
        let (rows, issues) = plan(raw, &[], &options).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].password.as_str(), "long----secret");
        assert_eq!(rows[1].info.number, "GPT-002");
        assert_eq!(rows[2].info.number, "GPT-003");
        assert!(rows[2].totp.is_empty());
        assert_eq!(
            issues.iter().map(|issue| issue.line).collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(!issues
            .iter()
            .any(|issue| issue.reason.contains("duplicate")));
        assert!(plan(raw, &rows, &options).unwrap().0.is_empty());
    }

    #[test]
    fn quick_import_reuses_a_deleted_number_without_renumbering_survivors() {
        let input = (1..=59)
            .map(|i| format!("user{i}@example.com----fixture----"))
            .collect::<Vec<_>>()
            .join("\n");
        let options = BatchOptions::default();
        let (mut rows, issues) = plan(&input, &[], &options).unwrap();
        assert!(issues.is_empty());
        assert_eq!(rows.remove(57).info.number, "GPT-058");
        let (next, issues) = plan(
            "next@example.com----fixture----\nextra@example.com----fixture----",
            &rows,
            &options,
        )
        .unwrap();
        assert!(issues.is_empty());
        assert_eq!(next[0].info.number, "GPT-058");
        assert_eq!(rows[57].info.number, "GPT-059");
        assert_eq!(next[1].info.number, "GPT-060");
    }

    #[test]
    fn applies_batch_settings_in_import_order_and_preserves_other_accounts() {
        let defaults = BatchOptions::default();
        let (mut accounts, _) = plan("old@example.com----old----", &[], &defaults).unwrap();
        accounts[0].info.number = "gpt-101".into();
        let mut options = BatchOptions {
            start_number: "100".into(),
            end_number: "102".into(),
            subscription_purchase_date: "2028-02-29".into(),
        };
        let (new, issues) = plan(
            "new1@example.com----one----\ninvalid\nnew2@example.com----two----",
            &accounts,
            &options,
        )
        .unwrap();
        assert_eq!(issues[0].line, 2);
        assert_eq!(new[0].info.number, "GPT-100");
        assert_eq!(new[1].info.number, "GPT-102");
        assert_eq!(new[1].info.subscription_purchase_date, "2028-02-29");
        let ids = [new[0].info.id, new[1].info.id];
        accounts.extend(new);
        accounts.swap(1, 2);

        options.end_number = "101".into();
        options.subscription_purchase_date = "2028-03-01".into();
        assert!(update_batch(&mut accounts, &ids, &options).is_err());
        assert_eq!(accounts[2].info.subscription_purchase_date, "2028-02-29");
        options.end_number = "103".into();
        options.start_number = "102".into();
        update_batch(&mut accounts, &ids, &options).unwrap();
        assert_eq!(accounts[2].info.number, "GPT-102");
        assert_eq!(accounts[1].info.number, "GPT-103");
        assert_eq!(accounts[1].info.subscription_purchase_date, "2028-03-01");
        assert_eq!(accounts[1].password.as_str(), "two");
        assert_eq!(accounts[0].info.number, "gpt-101");
        assert!(accounts[0].info.subscription_purchase_date.is_empty());

        options.start_number.clear();
        options.end_number.clear();
        options.subscription_purchase_date = "2027-02-29".into();
        assert!(update_batch(&mut accounts, &ids, &options).is_err());
        options.subscription_purchase_date = "2027-02-28".into();
        update_batch(&mut accounts, &ids, &options).unwrap();
        assert_eq!(accounts[2].info.number, "GPT-102");
        assert_eq!(accounts[2].info.subscription_purchase_date, "2027-02-28");
        assert!(update_batch(&mut accounts, &[ids[0], Uuid::new_v4()], &options).is_err());
    }
}

use crate::{config::Properties, launcher};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub struct Session {
    pub uuid: String,
    pub token: String,
    expires: Instant,
}
impl Session {
    pub fn valid(&self) -> bool {
        self.expires > Instant::now() + Duration::from_secs(30)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub ely_id: Option<String>,
    #[serde(default)]
    pub face: Option<String>,
    #[serde(default)]
    pub skin_face: Option<String>,
    #[serde(default)]
    pub skin_checked: u64,
    #[serde(skip)]
    pub skin_failure: Option<(Instant, &'static str)>,
    #[serde(skip)]
    session: Option<Arc<Session>>,
}
fn valid_name(s: &str) -> bool {
    (3..=16).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
impl Account {
    pub fn local(name: &str) -> Result<Self, String> {
        if !valid_name(name) {
            return Err("Ник должен содержать от 3 до 16 латинских букв, цифр или знаков _".into());
        }
        Ok(Self {
            name: name.into(),
            ely_id: None,
            face: None,
            skin_face: None,
            skin_checked: 0,
            skin_failure: None,
            session: None,
        })
    }
    pub fn visible_face(&self) -> Option<&str> {
        self.face.as_deref().or(self.skin_face.as_deref())
    }
    pub fn skin_due(&self, now: u64) -> bool {
        let ttl = if self.skin_face.is_some() {
            6 * 3600
        } else {
            1800
        };
        self.face.is_none()
            && self
                .skin_failure
                .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(300))
            && (self.skin_checked == 0 || self.skin_checked > now || now - self.skin_checked >= ttl)
    }
    pub fn provider(&self) -> &'static str {
        if self.ely_id.is_some() {
            "Ely.by"
        } else {
            "Локальный"
        }
    }
    pub fn logout(&mut self) {
        self.session = None;
    }
    pub fn launch(&self) -> Result<Option<Arc<Session>>, String> {
        let Some(id) = &self.ely_id else {
            return Ok(None);
        };
        self.session
            .clone()
            .filter(|s| s.valid() && &s.uuid == id)
            .map(Some)
            .ok_or_else(|| format!("Войди в Ely.by для запуска за {}.", self.name))
    }
}
#[derive(Serialize, Deserialize)]
pub struct Accounts {
    pub items: Vec<Account>,
    pub active: usize,
}
impl Accounts {
    pub fn load(props: &Properties) -> Self {
        if let Ok(data) = serde_json::from_str::<Self>(&props.get("accounts.v1", "")) {
            if data.active < data.items.len() && data.items.iter().all(|a| valid_name(&a.name)) {
                return data;
            }
        }
        let first = Account::local(props.get("username", "Player").trim())
            .unwrap_or_else(|_| Account::local("Player").unwrap());
        Self {
            items: vec![first],
            active: 0,
        }
    }
    pub fn save(&self, props: &mut Properties) {
        props.set(
            "accounts.v1",
            serde_json::to_string(self).expect("account metadata"),
        );
        props.set("username", self.current().name.clone());
    }
    pub fn current(&self) -> &Account {
        &self.items[self.active]
    }
    pub fn add(&mut self, a: Account) {
        if let Some(i) = self.items.iter().position(|old| {
            old.ely_id == a.ely_id && (a.ely_id.is_some() || old.name.eq_ignore_ascii_case(&a.name))
        }) {
            if a.ely_id.is_some() {
                let mut a = a;
                a.face = self.items[i].face.take();
                if self.items[i].name == a.name {
                    a.skin_face = self.items[i].skin_face.take();
                    a.skin_checked = self.items[i].skin_checked;
                }
                self.items[i] = a
            }
            self.active = i;
        } else {
            self.active = self.items.len();
            self.items.push(a)
        }
    }
    pub fn remove(&mut self, i: usize) {
        if self.items.len() == 1 || i >= self.items.len() {
            return;
        }
        self.items.remove(i);
        if self.active > i || self.active == self.items.len() {
            self.active -= 1
        }
    }
}
#[derive(Deserialize)]
struct Profile {
    name: String,
    id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    selected_profile: Profile,
    access_token: String,
}
impl Login {
    fn account(self) -> Result<Account, String> {
        let Profile { name, id } = self.selected_profile;
        let uuid = id.replace('-', "");
        if !valid_name(&name)
            || uuid.len() != 32
            || !uuid.bytes().all(|c| c.is_ascii_hexdigit())
            || self.access_token.is_empty()
        {
            return Err("Некорректный профиль Ely.by".into());
        }
        Ok(Account {
            name,
            ely_id: Some(uuid.clone()),
            face: None,
            skin_face: None,
            skin_checked: 0,
            skin_failure: None,
            session: Some(Arc::new(Session {
                uuid,
                token: self.access_token,
                expires: Instant::now() + Duration::from_secs(3600),
            })),
        })
    }
}
pub async fn login(username: String, mut password: String, otp: String) -> Result<Account, String> {
    if !otp.trim().is_empty() {
        password.push(':');
        password.push_str(otp.trim());
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| "Не удалось создать клиент Ely.by")?;
    let response=client.post("https://authserver.ely.by/auth/authenticate")
        .json(&serde_json::json!({"username":username.trim(),"password":password,"clientToken":launcher::java_name_uuid(&launcher::unique_stamp()),"requestUser":false}))
        .send().await.map_err(|_|"Нет соединения с Ely.by")?;
    match response.status().as_u16() {
        200 => response
            .json::<Login>()
            .await
            .map_err(|_| "Неверный ответ Ely.by")?
            .account(),
        401 => Err("Введи пароль и код двухфакторной аутентификации.".into()),
        403 => Err("Проверь логин, пароль и код Ely.by.".into()),
        429 => Err("Слишком много попыток. Попробуй позже.".into()),
        _ => Err("Сервис Ely.by временно недоступен.".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switch_and_remove() {
        let mut p = Properties::default();
        p.set("username", "Steve");
        let mut list = Accounts::load(&p);
        list.add(Account::local("Alex").unwrap());
        list.add(Account::local("steve").unwrap());
        assert_eq!(list.current().name, "Steve");
        list.active = 1;
        list.remove(0);
        list.remove(0);
        assert_eq!(list.current().name, "Alex");
        assert!(Account::local("bad nick").is_err());
    }
    #[test]
    fn no_secret_or_local_fallback() {
        let mut p = Properties::default();
        let mut list = Accounts::load(&p);
        let login = || {
            Login {
                selected_profile: Profile {
                    name: "Player".into(),
                    id: "a".repeat(32),
                },
                access_token: "private".into(),
            }
            .account()
            .unwrap()
        };
        list.add(login());
        list.add(login());
        assert_eq!(list.items.len(), 2);
        assert!(list.current().launch().unwrap().is_some());
        list.save(&mut p);
        assert!(!p.get("accounts.v1", "").contains("private"));
        assert!(Accounts::load(&p).current().launch().is_err());
        list.items[1].logout();
        assert!(list.current().launch().is_err());
    }
}

#[cfg(test)]
mod avatar_tests {
    use super::*;
    #[test]
    fn old_account_migrates_and_manual_skin_takes_priority() {
        let mut props = Properties::default();
        props.set(
            "accounts.v1",
            r#"{"items":[{"name":"LocalTest","ely_id":null,"face":"local"}],"active":0}"#,
        );
        let mut accounts = Accounts::load(&props);
        let account = &mut accounts.items[0];
        assert!(!account.skin_due(1));
        account.skin_face = Some("remote".into());
        account.skin_checked = 1;
        assert_eq!(account.visible_face(), Some("local"));
        account.face = None;
        accounts.save(&mut props);
        let reloaded = Accounts::load(&props);
        assert_eq!(reloaded.current().visible_face(), Some("remote"));
        assert!(!reloaded.current().skin_due(100));
        assert!(reloaded.current().skin_due(6 * 3600 + 1));
    }

    #[test]
    fn failed_refresh_keeps_the_last_face_and_defers_retry() {
        let mut a = Account::local("Example").unwrap();
        a.skin_face = Some("cached".into());
        a.skin_failure = Some((Instant::now(), "offline"));
        assert!(!a.skin_due(999999));
        assert_eq!(a.visible_face(), Some("cached"));
    }
}

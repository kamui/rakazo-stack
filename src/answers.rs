//! Setup's answers (spec §7, "Questions"), from one of two front ends: the wizard, which
//! asks on a terminal, and the no-questions mode, which reads environment variables and
//! `settings.json`. Later slices add their questions to both.

use std::fmt;
use std::io::{BufRead, IsTerminal, Write};

use crate::access::{AccessError, AccessMode, AuthKey, AuthKeyState};
use crate::composio;
use crate::memory::{MEMORY_VAR, Memory};
use crate::model_provider::{
    CHAT_PROVIDER_VAR, Choice, MEMORY_KEY, MEMORY_PROVIDER_VAR, PROVIDER_VAR, Provider,
};
use crate::runlog;
use crate::secrets::{PastedKey, Secrets};

pub const NO_QUESTIONS_OPTION: &str = "--no-questions";
pub const OWNER_EMAIL_VAR: &str = "RAKAZO_STACK_OWNER_EMAIL";
pub const OWNER_PASSWORD_VAR: &str = "RAKAZO_STACK_OWNER_PASSWORD";
pub const ACCESS_VAR: &str = "RAKAZO_STACK_ACCESS";
pub const DEVICE_NAME_VAR: &str = "RAKAZO_STACK_TAILSCALE_DEVICE_NAME";
pub const AUTH_KEY_VAR: &str = "RAKAZO_STACK_TS_AUTHKEY";
pub const INSTANCE_URL_VAR: &str = "RAKAZO_STACK_INSTANCE_URL";

/// Rakazo's own bounds, counted in UTF-16 code units as its JavaScript does:
/// `bootstrap-owner` refuses fewer than 16 and sign-in refuses more than 128.
const PASSWORD_MIN: usize = 16;
const PASSWORD_MAX: usize = 128;

/// How many times the wizard asks for the Owner password before setup gives up on it.
pub const PASSWORD_TRIES: usize = 3;

/// What setup does with the Owner password it asks for at fill-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordUse {
    /// Creates the Owner with it.
    NewOwner,
    /// Signs in as the Owner with it.
    SignIn,
    /// Signs in again after Rakazo rejected the last one.
    SignInAgain { tries_left: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    NoTerminal,
    NoAnswer,
    MissingEmail,
    InvalidEmail,
    MissingPassword,
    ShortPassword,
    LongPassword,
    PasswordsDiffer,
    UnknownProvider,
    /// Names the service whose key it is.
    InvalidKey(&'static str),
    /// Names the key's line in `secrets.env`.
    InvalidSavedKey(&'static str),
    UnknownMemory,
    Access(AccessError),
}

impl From<AccessError> for InputError {
    fn from(err: AccessError) -> Self {
        Self::Access(err)
    }
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTerminal => write!(
                f,
                "setup asks its questions on a terminal, and there isn't one. For a scripted run, use `rakazo-stack setup {NO_QUESTIONS_OPTION}`."
            ),
            Self::NoAnswer => f.write_str("no answer was given."),
            Self::MissingEmail => write!(
                f,
                "no Owner email. Set {OWNER_EMAIL_VAR} for a first run with {NO_QUESTIONS_OPTION}."
            ),
            Self::InvalidEmail => f.write_str("the Owner email isn't a valid address."),
            Self::MissingPassword => write!(
                f,
                "no Owner password. Set {OWNER_PASSWORD_VAR} for a first run with {NO_QUESTIONS_OPTION}."
            ),
            Self::ShortPassword => write!(
                f,
                "the Owner password needs at least {PASSWORD_MIN} characters."
            ),
            Self::LongPassword => write!(
                f,
                "the Owner password can have at most {PASSWORD_MAX} characters."
            ),
            Self::PasswordsDiffer => f.write_str("the two Owner passwords don't match."),
            Self::UnknownProvider => write!(
                f,
                "choose a listed provider number. With {NO_QUESTIONS_OPTION}, set {CHAT_PROVIDER_VAR} or {MEMORY_PROVIDER_VAR} to openrouter, openai, anthropic, gemini or none. Memory also accepts same when a chat key is set. Older scripts can use {PROVIDER_VAR}."
            ),
            Self::InvalidKey(service) => write!(
                f,
                "the {service} key has a space, quote or other character no key has."
            ),
            Self::InvalidSavedKey(key_name) => write!(
                f,
                "the {key_name} line in secrets.env isn't a usable key. Correct or remove it."
            ),
            Self::Access(err) => err.fmt(f),
            Self::UnknownMemory => write!(
                f,
                "memory is on or off (set {MEMORY_VAR} with {NO_QUESTIONS_OPTION})."
            ),
        }
    }
}

impl InputError {
    fn is_mistyped_password(&self) -> bool {
        matches!(
            self,
            Self::ShortPassword | Self::LongPassword | Self::PasswordsDiffer
        )
    }
}

/// The Owner password. It is never saved, logged or printed, so it has no `Display`
/// and its `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub fn new(text: String) -> Result<Self, InputError> {
        let units = text.encode_utf16().count();
        if units < PASSWORD_MIN {
            Err(InputError::ShortPassword)
        } else if units > PASSWORD_MAX {
            Err(InputError::LongPassword)
        } else {
            runlog::learn(|r| r.unnamed_secret("Owner password", &text));
            Ok(Self(text))
        }
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(hidden)")
    }
}

/// Rakazo's `bootstrap-owner` trims and lowercases the email before it stores it.
pub fn normalize_email(text: &str) -> Result<String, InputError> {
    let email = text.trim().to_lowercase();
    let valid = email
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'))
        && email.matches('@').count() == 1
        && !email.ends_with('.')
        && !email
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\'));
    if valid {
        Ok(email)
    } else {
        Err(InputError::InvalidEmail)
    }
}

#[derive(Debug)]
pub struct Answers {
    pub owner_email: String,
    /// Given at step 2: always on a first run, and in no-questions mode whenever its
    /// variable is set. A wizard re-run asks later, only if something will be filled in.
    pub owner_password: Option<Password>,
    pub model_provider: Choice,
    pub model_key: Option<PastedKey>,
    pub chat_key_saved: bool,
    pub memory_provider: Option<Provider>,
    pub memory_key: Option<PastedKey>,
    pub memory_key_saved: bool,
    pub composio_key: Option<PastedKey>,
    pub memory: Memory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeyRole {
    Chat,
    Memory(Memory),
}

pub struct ChatChoice {
    provider: Option<Provider>,
    combined: Option<Choice>,
}

#[derive(Clone, Copy)]
pub struct MemoryConfig {
    independent: Option<Provider>,
    enabled: Memory,
}

impl MemoryConfig {
    fn default_choice(self, chat_key: bool, fresh: bool) -> MemoryChoice {
        match (self.enabled, self.independent) {
            (Memory::Off, _) => MemoryChoice::Disabled,
            (_, Some(provider)) => MemoryChoice::Independent(provider),
            _ if chat_key => MemoryChoice::Same,
            _ if fresh => MemoryChoice::Independent(Provider::OpenRouter),
            _ => MemoryChoice::Disabled,
        }
    }

    fn select(self, choice: MemoryChoice) -> Self {
        match choice {
            MemoryChoice::Disabled => Self {
                enabled: Memory::Off,
                ..self
            },
            MemoryChoice::Same => Self {
                independent: None,
                enabled: Memory::On,
            },
            MemoryChoice::Independent(provider) => Self {
                independent: Some(provider),
                enabled: Memory::On,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemoryChoice {
    Same,
    Independent(Provider),
    Disabled,
}

/// One of setup's two front ends. Both produce the same [`Answers`].
pub trait FrontEnd {
    fn owner_email(&mut self, recorded: Option<&str>) -> Result<String, InputError>;
    /// The password at step 2. The wizard asks only on a first run, which needs it.
    fn password_now(&mut self, first_run: bool) -> Result<Option<Password>, InputError>;
    /// The password when a database-only setting will be filled in and none was given.
    fn password_for_fill_in(&mut self, used: PasswordUse) -> Result<Option<Password>, InputError>;
    fn model_provider(&mut self, recorded: Option<Choice>) -> Result<ChatChoice, InputError>;
    /// A new key for `provider`; `None` keeps the saved one, if there is one.
    fn model_key(
        &mut self,
        provider: Provider,
        role: KeyRole,
        legacy_env: bool,
        saved: bool,
    ) -> Result<Option<PastedKey>, InputError>;
    /// A new Composio key; `None` keeps the saved one, if there is one.
    fn composio_key(&mut self, saved: bool) -> Result<Option<PastedKey>, InputError>;
    fn memory(
        &mut self,
        config: MemoryConfig,
        chat_key: bool,
        first_run: bool,
    ) -> Result<MemoryConfig, InputError>;
    /// "Check again" (true) or "Continue without it", when ZDR only is off.
    fn check_zdr_again(&mut self) -> bool;
    /// "… was removed in Rakazo. Add it back? [y/N]"
    fn add_back(&mut self, question: &str) -> bool;
    fn access(&mut self, recorded: AccessMode) -> Result<String, InputError>;
    /// `current` is the recorded name, or the default.
    fn device_name(&mut self, current: &str) -> Result<String, InputError>;
    /// A newly given auth key; `None` keeps what the Instance has.
    fn auth_key(&mut self, state: AuthKeyState) -> Result<Option<AuthKey>, InputError>;
    fn instance_url(&mut self, recorded: Option<&str>) -> Result<String, InputError>;
    /// Whether an Instance URL arrives whether or not it's asked for.
    fn offers_instance_url(&self) -> bool;
    /// Shows the warning and says whether to switch the Instance URL.
    fn confirm_switch(&mut self, warning: &str) -> bool;
}

/// Step 2: stops on invalid input, before anything changes.
pub fn collect(
    front: &mut dyn FrontEnd,
    recorded_email: Option<&str>,
    recorded_provider: Option<Choice>,
    recorded_memory: Option<Memory>,
    recorded_independent: Option<Provider>,
    secrets: &Secrets,
    first_run: bool,
) -> Result<Answers, InputError> {
    let owner_email = normalize_email(&front.owner_email(recorded_email)?)?;
    let owner_password = front.password_now(first_run)?;
    if first_run && owner_password.is_none() {
        return Err(InputError::MissingPassword);
    }
    let chosen = front.model_provider(recorded_provider)?;
    let chat = chosen.provider;
    let legacy_memory = match chosen.combined {
        Some(Choice::MemoryOnly(provider)) => Some(provider),
        Some(Choice::Shared(provider)) if Some(provider) != chat => Some(provider),
        _ => None,
    };
    let old_memory_only = match recorded_provider {
        Some(Choice::MemoryOnly(provider)) => Some(provider),
        _ => None,
    };
    let recorded_chat = recorded_provider.and_then(Choice::chat_provider);
    let (model_key, chat_key_saved) = match chat {
        Some(provider) => {
            let share = chosen.combined == Some(Choice::Shared(provider));
            let slot = if share
                && recorded_chat.is_none()
                && recorded_independent == chat
                && secrets.get(provider.key_name()).is_none()
            {
                provider.memory_key_name()
            } else {
                provider.key_name()
            };
            let memory_reserved = legacy_memory == chat
                || (chosen.combined.is_none()
                    && (old_memory_only == chat
                        || (recorded_independent == chat
                            && secrets.get(provider.key_name()).is_none())));
            let saved = secrets.get(slot).filter(|_| {
                (share || old_memory_only != chat) && (!memory_reserved || recorded_chat == chat)
            });
            let key = pasted_key(saved, slot, |saved| {
                front.model_key(provider, KeyRole::Chat, !memory_reserved, saved)
            })?;
            let unchanged = key.as_ref().is_some_and(|key| Some(key.expose()) == saved);
            (key, unchanged)
        }
        None => (None, false),
    };
    let independent = if chosen.combined.is_some() {
        legacy_memory
    } else {
        recorded_independent.or(old_memory_only)
    };
    let enabled = if chosen.combined == Some(Choice::None) && chat.is_some() {
        Memory::Off
    } else {
        recorded_memory.unwrap_or_default()
    };
    let config = front.memory(
        MemoryConfig {
            independent,
            enabled,
        },
        model_key.is_some(),
        recorded_provider.is_none(),
    )?;
    let memory_provider = config.independent;
    let memory = config.enabled;
    let (memory_key, memory_key_saved) = match memory_provider {
        Some(provider) => {
            let legacy_slot = old_memory_only == Some(provider)
                || (legacy_memory == Some(provider)
                    && (chat != Some(provider) || chat != recorded_chat));
            let slot = if legacy_slot && secrets.get(provider.memory_key_name()).is_none() {
                provider.key_name()
            } else {
                provider.memory_key_name()
            };
            let saved = secrets.get(slot);
            let legacy_env = legacy_memory == Some(provider)
                || (chosen.combined.is_none()
                    && (old_memory_only == Some(provider)
                        || (recorded_independent == Some(provider) && chat != Some(provider))));
            let key = pasted_key(saved, slot, |saved| {
                front.model_key(provider, KeyRole::Memory(memory), legacy_env, saved)
            })?;
            let unchanged = key.as_ref().is_some_and(|key| Some(key.expose()) == saved);
            (key, unchanged)
        }
        None => (None, false),
    };
    let composio_key = pasted_key(
        secrets.get(composio::KEY_NAME),
        composio::KEY_NAME,
        |saved| front.composio_key(saved),
    )?;
    Ok(Answers {
        owner_email,
        owner_password,
        model_provider: chat.map_or(Choice::None, Choice::Shared),
        model_key,
        chat_key_saved,
        memory_provider,
        memory_key,
        memory_key_saved,
        composio_key,
        memory,
    })
}

/// The key `ask` gives, or else the saved one. `ask` is told whether there is one.
fn pasted_key(
    saved: Option<&str>,
    key_name: &'static str,
    ask: impl FnOnce(bool) -> Result<Option<PastedKey>, InputError>,
) -> Result<Option<PastedKey>, InputError> {
    let saved = saved.filter(|key| !key.is_empty());
    if let Some(key) = ask(saved.is_some())? {
        return Ok(Some(key));
    }
    saved
        .map(|key| PastedKey::new(key).ok_or(InputError::InvalidSavedKey(key_name)))
        .transpose()
}

/// Each answer comes from its environment variable, then `settings.json`, then the
/// wizard's default. An answer with no default stops the run when neither gives it.
pub struct NoQuestions<F: Fn(&str) -> Option<String>> {
    pub env: F,
}

impl<F: Fn(&str) -> Option<String>> NoQuestions<F> {
    fn var(&self, name: &str) -> Option<String> {
        (self.env)(name).filter(|value| !value.is_empty())
    }

    fn pasted(
        &self,
        key_name: &str,
        service: &'static str,
    ) -> Result<Option<PastedKey>, InputError> {
        self.var(&format!("RAKAZO_STACK_{key_name}"))
            .map(|text| PastedKey::new(&text).ok_or(InputError::InvalidKey(service)))
            .transpose()
    }
}

impl<F: Fn(&str) -> Option<String>> FrontEnd for NoQuestions<F> {
    fn owner_email(&mut self, recorded: Option<&str>) -> Result<String, InputError> {
        self.var(OWNER_EMAIL_VAR)
            .or_else(|| recorded.map(str::to_string))
            .ok_or(InputError::MissingEmail)
    }

    fn password_now(&mut self, _first_run: bool) -> Result<Option<Password>, InputError> {
        self.var(OWNER_PASSWORD_VAR).map(Password::new).transpose()
    }

    fn password_for_fill_in(&mut self, _: PasswordUse) -> Result<Option<Password>, InputError> {
        Ok(None)
    }

    fn model_provider(&mut self, recorded: Option<Choice>) -> Result<ChatChoice, InputError> {
        let combined = self
            .var(PROVIDER_VAR)
            .map(|text| Choice::parse(&text).ok_or(InputError::UnknownProvider))
            .transpose()?;
        let provider = match self.var(CHAT_PROVIDER_VAR) {
            Some(text) => Choice::parse(&text)
                .filter(|choice| !matches!(choice, Choice::MemoryOnly(_)))
                .ok_or(InputError::UnknownProvider)?,
            None => combined.or(recorded).unwrap_or_default(),
        };
        Ok(ChatChoice {
            provider: provider.chat_provider(),
            combined,
        })
    }

    fn model_key(
        &mut self,
        provider: Provider,
        role: KeyRole,
        legacy_env: bool,
        _saved: bool,
    ) -> Result<Option<PastedKey>, InputError> {
        let slot = match role {
            KeyRole::Chat => "CHAT_API_KEY",
            KeyRole::Memory(_) => MEMORY_KEY,
        };
        let key = self.pasted(slot, provider.name())?;
        if key.is_none() && legacy_env {
            self.pasted(provider.key_name(), provider.name())
        } else {
            Ok(key)
        }
    }

    fn composio_key(&mut self, _saved: bool) -> Result<Option<PastedKey>, InputError> {
        self.pasted(composio::KEY_NAME, "Composio")
    }

    fn memory(
        &mut self,
        config: MemoryConfig,
        chat_key: bool,
        fresh: bool,
    ) -> Result<MemoryConfig, InputError> {
        if let Some(text) = self.var(MEMORY_PROVIDER_VAR) {
            return match text.trim().to_ascii_lowercase().as_str() {
                "same" if chat_key => Ok(MemoryChoice::Same),
                "none" => Ok(MemoryChoice::Disabled),
                value => Provider::ALL
                    .into_iter()
                    .find(|p| p.id() == value)
                    .map(MemoryChoice::Independent)
                    .ok_or(InputError::UnknownProvider),
            }
            .map(|choice| config.select(choice));
        }
        let enabled = match self.var(MEMORY_VAR) {
            Some(text) => Memory::parse(&text).ok_or(InputError::UnknownMemory)?,
            None => config.enabled,
        };
        let config = MemoryConfig { enabled, ..config };
        if fresh
            && self.var(PROVIDER_VAR).is_none()
            && (self.var(CHAT_PROVIDER_VAR).is_some()
                || self.var(&format!("RAKAZO_STACK_{MEMORY_KEY}")).is_some())
        {
            Ok(config.select(config.default_choice(chat_key, fresh)))
        } else {
            Ok(config)
        }
    }

    fn check_zdr_again(&mut self) -> bool {
        false
    }

    fn add_back(&mut self, _question: &str) -> bool {
        false
    }

    fn access(&mut self, recorded: AccessMode) -> Result<String, InputError> {
        Ok(self
            .var(ACCESS_VAR)
            .unwrap_or_else(|| recorded.as_str().to_string()))
    }

    fn device_name(&mut self, current: &str) -> Result<String, InputError> {
        Ok(self
            .var(DEVICE_NAME_VAR)
            .unwrap_or_else(|| current.to_string()))
    }

    fn auth_key(&mut self, _state: AuthKeyState) -> Result<Option<AuthKey>, InputError> {
        let key = self.var(AUTH_KEY_VAR);
        Ok(key.map(|key| AuthKey::parse(&key)).transpose()?)
    }

    fn instance_url(&mut self, recorded: Option<&str>) -> Result<String, InputError> {
        self.var(INSTANCE_URL_VAR)
            .or_else(|| recorded.map(str::to_string))
            .ok_or_else(|| AccessError::MissingUrl.into())
    }

    fn offers_instance_url(&self) -> bool {
        self.var(INSTANCE_URL_VAR).is_some()
    }

    /// A scripted change of choice is already deliberate, so it only warns.
    fn confirm_switch(&mut self, warning: &str) -> bool {
        runlog::say(warning);
        true
    }
}

/// How the wizard reads a line. `secret` doesn't echo.
pub trait Prompt {
    fn line(&mut self, question: &str) -> Option<String>;
    fn secret(&mut self, question: &str) -> Option<String>;
}

pub struct Wizard<P: Prompt> {
    pub prompt: P,
}

impl<P: Prompt> Wizard<P> {
    /// An answer where Enter takes what's shown in brackets.
    fn prefilled(&mut self, question: &str, current: &str) -> Result<String, InputError> {
        let answer = self
            .prompt
            .line(&format!("{question} [{current}]: "))
            .ok_or(InputError::NoAnswer)?;
        Ok(match answer.trim() {
            "" => current.to_string(),
            answer => answer.to_string(),
        })
    }

    fn select_provider<T: Copy + PartialEq>(
        &mut self,
        title: &str,
        options: &[(T, &str)],
        default: T,
    ) -> Result<Option<T>, InputError> {
        let mut question = title.to_owned();
        for (index, (_, label)) in options.iter().enumerate() {
            question.push_str(&format!("\n  {}. {label}", index + 1));
        }
        let index = options
            .iter()
            .position(|(value, _)| *value == default)
            .unwrap();
        let answer = self
            .prompt
            .line(&format!("{question}\nChoose a provider [{}]: ", index + 1))
            .ok_or(InputError::NoAnswer)?;
        let answer = answer.trim();
        if answer.is_empty() {
            return Ok(None);
        }
        let choice = answer
            .parse::<usize>()
            .ok()
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| options.get(index));
        choice
            .map(|(value, _)| Some(*value))
            .ok_or(InputError::UnknownProvider)
    }

    fn yes(&mut self, question: &str) -> bool {
        self.prompt
            .line(&format!("{question} [y/N] "))
            .is_some_and(|answer| matches!(answer.trim(), "y" | "Y" | "yes" | "Yes"))
    }

    /// A key typed without echo. `None` on Enter, which keeps a saved one.
    fn pasted(
        &mut self,
        label: &str,
        saved: bool,
        service: &'static str,
    ) -> Result<Option<PastedKey>, InputError> {
        let question = if saved {
            format!("{label}: set, press Enter to keep, or paste a new one: ")
        } else {
            format!("{label} (blank for none): ")
        };
        let answer = self.prompt.secret(&question).ok_or(InputError::NoAnswer)?;
        if answer.trim().is_empty() {
            return Ok(None);
        }
        PastedKey::new(&answer)
            .map(Some)
            .ok_or(InputError::InvalidKey(service))
    }

    /// Calls `ask` until it gives a password, at most `tries` times. After a mistyped
    /// password, the next question starts with what was wrong.
    fn retrying(
        &mut self,
        tries: usize,
        mut note: String,
        ask: fn(&mut Self, &str) -> Result<Password, InputError>,
    ) -> Result<Password, InputError> {
        let mut tries_left = tries;
        loop {
            tries_left -= 1;
            match ask(self, &note) {
                Err(err) if tries_left > 0 && err.is_mistyped_password() => {
                    note = try_again(&err.to_string(), tries_left);
                }
                result => return result,
            }
        }
    }

    fn new_password(&mut self) -> Result<Password, InputError> {
        self.retrying(PASSWORD_TRIES, String::new(), Self::new_password_once)
    }

    fn new_password_once(&mut self, note: &str) -> Result<Password, InputError> {
        let question = format!("{note}Owner password (at least {PASSWORD_MIN} characters): ");
        let first = self.prompt.secret(&question).ok_or(InputError::NoAnswer)?;
        let password = Password::new(first)?;
        let again = self
            .prompt
            .secret("Owner password again: ")
            .ok_or(InputError::NoAnswer)?;
        if again == password.expose() {
            Ok(password)
        } else {
            Err(InputError::PasswordsDiffer)
        }
    }

    fn existing_password_once(&mut self, note: &str) -> Result<Password, InputError> {
        let question =
            format!("{note}Owner password (the one you already sign in to Rakazo with): ");
        let answer = self.prompt.secret(&question).ok_or(InputError::NoAnswer)?;
        Password::new(answer)
    }
}

/// "The two Owner passwords don't match. Try again (2 tries left).", on its own line.
fn try_again(reason: &str, tries_left: usize) -> String {
    let mut chars = reason.chars();
    let first: String = chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    let tries = if tries_left == 1 { "try" } else { "tries" };
    format!(
        "{first}{} Try again ({tries_left} {tries} left).\n",
        chars.as_str()
    )
}

impl<P: Prompt> FrontEnd for Wizard<P> {
    fn owner_email(&mut self, recorded: Option<&str>) -> Result<String, InputError> {
        let question = match recorded {
            Some(email) => format!("Owner email [{email}]: "),
            None => "Owner email: ".to_string(),
        };
        let answer = self.prompt.line(&question).ok_or(InputError::NoAnswer)?;
        match (answer.trim(), recorded) {
            ("", Some(email)) => Ok(email.to_string()),
            (answer, _) => Ok(answer.to_string()),
        }
    }

    fn password_now(&mut self, first_run: bool) -> Result<Option<Password>, InputError> {
        if first_run {
            self.new_password().map(Some)
        } else {
            Ok(None)
        }
    }

    fn password_for_fill_in(&mut self, used: PasswordUse) -> Result<Option<Password>, InputError> {
        let password = match used {
            PasswordUse::NewOwner => self.new_password(),
            PasswordUse::SignIn => {
                self.retrying(PASSWORD_TRIES, String::new(), Self::existing_password_once)
            }
            PasswordUse::SignInAgain { tries_left } => {
                let note = try_again("Rakazo didn't accept that password.", tries_left);
                self.retrying(1, note, Self::existing_password_once)
            }
        };
        password.map(Some)
    }

    fn model_provider(&mut self, recorded: Option<Choice>) -> Result<ChatChoice, InputError> {
        let default = recorded.unwrap_or_default().chat_provider();
        let mut options: Vec<_> = Provider::ALL
            .into_iter()
            .map(|p| (Some(p), p.name()))
            .collect();
        options.push((None, "Configure in Rakazo (subscriptions or personal keys)"));
        let chosen = self
            .select_provider("Rakazo — Chat", &options, default)?
            .unwrap_or(default);
        Ok(ChatChoice {
            provider: chosen,
            combined: None,
        })
    }

    fn model_key(
        &mut self,
        provider: Provider,
        role: KeyRole,
        _: bool,
        saved: bool,
    ) -> Result<Option<PastedKey>, InputError> {
        if role == KeyRole::Memory(Memory::Off) {
            return Ok(None);
        }
        let name = provider.name();
        let billing = if provider == Provider::Gemini {
            ", which must be billing-enabled"
        } else {
            ""
        };
        self.pasted(&format!("{name} API key{billing}"), saved, name)
    }

    fn composio_key(&mut self, saved: bool) -> Result<Option<PastedKey>, InputError> {
        self.pasted("Composio project API key", saved, "Composio")
    }

    fn memory(
        &mut self,
        config: MemoryConfig,
        chat_key: bool,
        fresh: bool,
    ) -> Result<MemoryConfig, InputError> {
        let mut options = Vec::new();
        if chat_key {
            options.push((
                MemoryChoice::Same,
                "Use the same provider and API key as Rakazo",
            ));
        }
        options.extend(Provider::ALL.map(|p| (MemoryChoice::Independent(p), p.name())));
        options.push((MemoryChoice::Disabled, "Disable memory"));
        let default = config.default_choice(chat_key, fresh);
        let answer = self.select_provider("Hindsight — Memory", &options, default)?;
        Ok(config.select(answer.unwrap_or(default)))
    }

    fn check_zdr_again(&mut self) -> bool {
        self.prompt
            .line("Check again (c), or continue without it (Enter)? ")
            .is_some_and(|answer| matches!(answer.trim(), "c" | "C"))
    }

    fn add_back(&mut self, question: &str) -> bool {
        self.yes(question)
    }

    fn access(&mut self, recorded: AccessMode) -> Result<String, InputError> {
        self.prefilled(
            "Access: localhost, tailscale, or bring-your-own (advanced, unsupported)",
            recorded.as_str(),
        )
    }

    fn device_name(&mut self, current: &str) -> Result<String, InputError> {
        self.prefilled("Tailscale device name", current)
    }

    fn auth_key(&mut self, state: AuthKeyState) -> Result<Option<AuthKey>, InputError> {
        let question = match state {
            AuthKeyState::Needed => "Tailscale auth key (not ephemeral): ",
            AuthKeyState::Saved => {
                "Tailscale auth key: set, press Enter to keep, or paste a new one: "
            }
            AuthKeyState::Joined => {
                "Tailscale auth key (this Instance has joined; press Enter, or paste a new one to join again): "
            }
        };
        let answer = self.prompt.secret(question).ok_or(InputError::NoAnswer)?;
        match answer.trim() {
            "" => Ok(None),
            key => Ok(Some(AuthKey::parse(key)?)),
        }
    }

    fn instance_url(&mut self, recorded: Option<&str>) -> Result<String, InputError> {
        match recorded {
            Some(url) => self.prefilled("Instance URL", url),
            None => self
                .prompt
                .line("Instance URL (https://…): ")
                .ok_or(InputError::NoAnswer),
        }
    }

    fn offers_instance_url(&self) -> bool {
        false
    }

    fn confirm_switch(&mut self, warning: &str) -> bool {
        self.yes(&format!("{warning}\nSwitch?"))
    }
}

/// The wizard's prompt on the process's own terminal.
pub struct Terminal;

impl Terminal {
    pub fn attached() -> Result<Self, InputError> {
        if std::io::stdin().is_terminal() {
            Ok(Self)
        } else {
            Err(InputError::NoTerminal)
        }
    }

    fn read_line(question: &str) -> Option<String> {
        print!("{question}");
        std::io::stdout().flush().ok()?;
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_string()),
        }
    }
}

impl Prompt for Terminal {
    fn line(&mut self, question: &str) -> Option<String> {
        Self::read_line(question)
    }

    /// Reads byte by byte with signals off, so Ctrl-C can't kill the program while the
    /// terminal's echo is off.
    fn secret(&mut self, question: &str) -> Option<String> {
        use rustix::termios::{
            LocalModes, OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr,
        };
        let stdin = std::io::stdin();
        let saved = tcgetattr(&stdin).ok()?;
        let mut quiet = saved.clone();
        quiet
            .local_modes
            .remove(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG);
        quiet.special_codes[SpecialCodeIndex::VMIN] = 1;
        quiet.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(&stdin, OptionalActions::Now, &quiet).ok()?;
        print!("{question}");
        let _ = std::io::stdout().flush();
        let typed = read_secret(stdin.lock());
        let _ = tcsetattr(&stdin, OptionalActions::Now, &saved);
        println!();
        match typed {
            Typed::Line(line) => Some(line),
            Typed::End => None,
            Typed::Interrupted => std::process::exit(130),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Typed {
    Line(String),
    End,
    Interrupted,
}

const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;
const BACKSPACE: u8 = 0x08;
const DELETE: u8 = 0x7f;

/// Line editing for a terminal in non-canonical mode, which no longer does it itself.
fn read_secret(input: impl BufRead) -> Typed {
    let mut line = Vec::new();
    for byte in input.bytes() {
        match byte {
            Err(_) => return Typed::End,
            Ok(CTRL_C) => return Typed::Interrupted,
            Ok(CTRL_D) if line.is_empty() => return Typed::End,
            Ok(b'\r' | b'\n') => return Typed::Line(String::from_utf8_lossy(&line).into_owned()),
            Ok(BACKSPACE | DELETE) => while line.pop().is_some_and(|b| b & 0xc0 == 0x80) {},
            Ok(byte) => line.push(byte),
        }
    }
    if line.is_empty() {
        Typed::End
    } else {
        Typed::Line(String::from_utf8_lossy(&line).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const GOOD: &str = "correct-horse-battery";

    #[test]
    fn reads_a_secret_with_line_editing_and_stops_on_ctrl_c() {
        assert_eq!(read_secret(&b"secret\r"[..]), Typed::Line("secret".into()));
        assert_eq!(
            read_secret(&b"sex\x7fcret\n"[..]),
            Typed::Line("secret".into())
        );
        assert_eq!(
            read_secret("caf\u{e9}\x7fe\r".as_bytes()),
            Typed::Line("cafe".into())
        );
        assert_eq!(read_secret(&b"\x7f\x7fok\r"[..]), Typed::Line("ok".into()));
        assert_eq!(read_secret(&b"half\x03typed\r"[..]), Typed::Interrupted);
        assert_eq!(read_secret(&b"\x04"[..]), Typed::End);
        assert_eq!(read_secret(&b""[..]), Typed::End);
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        }
    }

    /// `collect` with nothing recorded about the Model provider.
    fn collect_owner(
        front: &mut dyn FrontEnd,
        recorded_email: Option<&str>,
        first_run: bool,
    ) -> Result<Answers, InputError> {
        collect(
            front,
            recorded_email,
            None,
            None,
            None,
            &Secrets::default(),
            first_run,
        )
    }

    struct Scripted {
        lines: VecDeque<&'static str>,
        asked: Vec<String>,
    }

    impl Scripted {
        fn new(lines: &[&'static str]) -> Self {
            Self {
                lines: lines.iter().copied().collect(),
                asked: Vec::new(),
            }
        }
    }

    impl Prompt for Scripted {
        fn line(&mut self, question: &str) -> Option<String> {
            self.asked.push(question.to_string());
            self.lines.pop_front().map(str::to_string)
        }
        fn secret(&mut self, question: &str) -> Option<String> {
            self.line(question)
        }
    }

    #[test]
    fn passwords_need_16_to_128_utf16_units() {
        assert_eq!(
            Password::new("a".repeat(15)).unwrap_err(),
            InputError::ShortPassword
        );
        assert!(Password::new("a".repeat(16)).is_ok());
        assert!(Password::new("a".repeat(128)).is_ok());
        assert_eq!(
            Password::new("a".repeat(129)).unwrap_err(),
            InputError::LongPassword
        );
        assert!(
            Password::new("🔑".repeat(8)).is_ok(),
            "8 astral chars are 16 units"
        );
        assert_eq!(
            format!("{:?}", Password::new(GOOD.into()).unwrap()),
            "Password(hidden)"
        );
    }

    #[test]
    fn emails_are_normalized_like_bootstrap_owner() {
        assert_eq!(
            normalize_email("  Owner@Example.COM ").unwrap(),
            "owner@example.com"
        );
        for bad in [
            "",
            "owner",
            "@example.com",
            "owner@example",
            "a@b@example.com",
            "o wner@example.com",
            "o'wner@example.com",
        ] {
            assert_eq!(normalize_email(bad), Err(InputError::InvalidEmail), "{bad}");
        }
    }

    #[test]
    fn a_first_scripted_run_takes_its_answers_from_the_environment() {
        let mut front = NoQuestions {
            env: env(&[
                (OWNER_EMAIL_VAR, "owner@example.com"),
                (OWNER_PASSWORD_VAR, GOOD),
            ]),
        };
        let answers = collect_owner(&mut front, None, true).unwrap();
        assert_eq!(answers.owner_email, "owner@example.com");
        assert_eq!(answers.owner_password.unwrap().expose(), GOOD);
    }

    #[test]
    fn a_first_scripted_run_stops_without_an_email_or_with_a_bad_password() {
        let mut no_email = NoQuestions {
            env: env(&[(OWNER_PASSWORD_VAR, GOOD)]),
        };
        assert_eq!(
            collect_owner(&mut no_email, None, true).unwrap_err(),
            InputError::MissingEmail
        );
        let mut no_password = NoQuestions {
            env: env(&[(OWNER_EMAIL_VAR, "owner@example.com")]),
        };
        assert_eq!(
            collect_owner(&mut no_password, None, true).unwrap_err(),
            InputError::MissingPassword
        );
        let mut short = NoQuestions {
            env: env(&[
                (OWNER_EMAIL_VAR, "owner@example.com"),
                (OWNER_PASSWORD_VAR, "fifteen-chars!!"),
            ]),
        };
        assert_eq!(
            collect_owner(&mut short, None, true).unwrap_err(),
            InputError::ShortPassword
        );
    }

    #[test]
    fn a_scripted_rerun_uses_settings_and_needs_no_password() {
        let mut front = NoQuestions { env: env(&[]) };
        let answers = collect_owner(&mut front, Some("owner@example.com"), false).unwrap();
        assert_eq!(answers.owner_email, "owner@example.com");
        assert!(answers.owner_password.is_none());
        assert!(
            front
                .password_for_fill_in(PasswordUse::SignIn)
                .unwrap()
                .is_none()
        );
        assert!(!front.add_back("Add it back?"));

        let mut changed = NoQuestions {
            env: env(&[(OWNER_EMAIL_VAR, "new@example.com")]),
        };
        let answers = collect_owner(&mut changed, Some("owner@example.com"), false).unwrap();
        assert_eq!(answers.owner_email, "new@example.com");
    }

    #[test]
    fn the_wizard_asks_twice_on_a_first_run() {
        let mut wizard = Wizard {
            prompt: Scripted::new(&["owner@example.com", GOOD, GOOD, "", "", "5", ""]),
        };
        let answers = collect_owner(&mut wizard, None, true).unwrap();
        assert_eq!(answers.owner_password.unwrap().expose(), GOOD);
        assert_eq!(wizard.prompt.asked.len(), 7);

        const OTHER: &str = "correct-horse-battery-staple";
        let mut differ = Wizard {
            prompt: Scripted::new(&["owner@example.com", GOOD, OTHER, GOOD, OTHER, GOOD, OTHER]),
        };
        assert_eq!(
            collect_owner(&mut differ, None, true).unwrap_err(),
            InputError::PasswordsDiffer
        );
        let short = "fifteen-chars!!";
        let mut short = Wizard {
            prompt: Scripted::new(&["owner@example.com", short, short, short]),
        };
        assert_eq!(
            collect_owner(&mut short, None, true).unwrap_err(),
            InputError::ShortPassword
        );
    }

    #[test]
    fn a_mistyped_password_is_asked_again_up_to_three_times() {
        let mut wizard = Wizard {
            prompt: Scripted::new(&[
                "owner@example.com",
                GOOD,
                "correct-horse-battery-staple",
                "fifteen-chars!!",
                GOOD,
                GOOD,
                "",
                "",
                "5",
                "",
            ]),
        };
        let answers = collect_owner(&mut wizard, None, true).unwrap();
        assert_eq!(answers.owner_password.unwrap().expose(), GOOD);
        assert_eq!(
            wizard.prompt.asked[1..6],
            [
                "Owner password (at least 16 characters): ",
                "Owner password again: ",
                "The two Owner passwords don't match. Try again (2 tries left).\nOwner password (at least 16 characters): ",
                "The Owner password needs at least 16 characters. Try again (1 try left).\nOwner password (at least 16 characters): ",
                "Owner password again: ",
            ]
        );
    }

    #[test]
    fn a_wizard_rerun_prefills_the_email_and_asks_no_password() {
        let mut wizard = Wizard {
            prompt: Scripted::new(&["", "", "", "5", ""]),
        };
        let answers = collect_owner(&mut wizard, Some("owner@example.com"), false).unwrap();
        assert_eq!(answers.owner_email, "owner@example.com");
        assert!(answers.owner_password.is_none());
        assert_eq!(
            wizard.prompt.asked,
            [
                "Owner email [owner@example.com]: ",
                "Rakazo — Chat\n  1. OpenRouter\n  2. OpenAI\n  3. Anthropic\n  4. Gemini\n  5. Configure in Rakazo (subscriptions or personal keys)\nChoose a provider [1]: ",
                "OpenRouter API key (blank for none): ",
                "Hindsight — Memory\n  1. OpenRouter\n  2. OpenAI\n  3. Anthropic\n  4. Gemini\n  5. Disable memory\nChoose a provider [1]: ",
                "Composio project API key (blank for none): ",
            ]
        );
    }

    #[test]
    fn a_wizard_fill_in_asks_once_for_the_password_already_set() {
        let password = "a-long-owner-password";
        let mut existing = Wizard {
            prompt: Scripted::new(&[password]),
        };
        let given = existing
            .password_for_fill_in(PasswordUse::SignIn)
            .unwrap()
            .unwrap();
        assert_eq!(given.expose(), password);
        assert_eq!(
            existing.prompt.asked,
            ["Owner password (the one you already sign in to Rakazo with): "]
        );

        let mut new_owner = Wizard {
            prompt: Scripted::new(&[password, password]),
        };
        assert!(
            new_owner
                .password_for_fill_in(PasswordUse::NewOwner)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            new_owner.prompt.asked,
            [
                "Owner password (at least 16 characters): ",
                "Owner password again: ",
            ]
        );

        let mut rejected = Wizard {
            prompt: Scripted::new(&[password]),
        };
        let used = PasswordUse::SignInAgain { tries_left: 2 };
        assert!(rejected.password_for_fill_in(used).unwrap().is_some());
        assert_eq!(
            rejected.prompt.asked,
            [
                "Rakazo didn't accept that password. Try again (2 tries left).\nOwner password (the one you already sign in to Rakazo with): "
            ]
        );
    }

    #[test]
    fn the_wizard_adds_back_only_on_yes() {
        let mut wizard = Wizard {
            prompt: Scripted::new(&["", "y"]),
        };
        assert!(!wizard.add_back("Add it back?"));
        assert!(wizard.add_back("Add it back?"));
        assert_eq!(wizard.prompt.asked[0], "Add it back? [y/N] ");
    }

    const SAVED: &str = "ANTHROPIC_API_KEY=placeholder-saved\n";

    fn anthropic() -> Choice {
        Choice::Shared(Provider::Anthropic)
    }

    fn model(
        front: &mut dyn FrontEnd,
        recorded: Option<Choice>,
        secrets: &str,
    ) -> Result<(Choice, Option<String>), InputError> {
        let answers = collect(
            front,
            Some("owner@example.com"),
            recorded,
            None,
            None,
            &Secrets::parse(secrets),
            false,
        )?;
        let key = answers.model_key.map(|key| key.expose().to_string());
        Ok((answers.model_provider, key))
    }

    #[test]
    fn a_scripted_run_takes_the_provider_and_its_key_from_the_environment_first() {
        let mut nothing = NoQuestions { env: env(&[]) };
        assert_eq!(
            model(&mut nothing, None, ""),
            Ok((Choice::default(), None)),
            "OpenRouter is the default, and a blank key is allowed"
        );
        assert_eq!(
            model(&mut nothing, Some(anthropic()), SAVED),
            Ok((anthropic(), Some("placeholder-saved".into())))
        );

        let mut given = NoQuestions {
            env: env(&[
                (PROVIDER_VAR, "anthropic"),
                ("RAKAZO_STACK_ANTHROPIC_API_KEY", "placeholder-new"),
                ("RAKAZO_STACK_OPENROUTER_API_KEY", "placeholder-other"),
            ]),
        };
        assert_eq!(
            model(&mut given, Some(Choice::None), SAVED),
            Ok((anthropic(), Some("placeholder-new".into())))
        );

        let mut none = NoQuestions {
            env: env(&[(PROVIDER_VAR, "none")]),
        };
        assert_eq!(
            model(&mut none, Some(anthropic()), SAVED),
            Ok((Choice::None, None))
        );
    }

    #[test]
    fn scripted_rerun_shares_a_later_openrouter_key_after_a_keyless_default_setup() {
        let mut front = NoQuestions {
            env: env(&[
                (OWNER_EMAIL_VAR, "owner@example.com"),
                (OWNER_PASSWORD_VAR, "placeholder-password"),
            ]),
        };
        let initial = collect_owner(&mut front, None, true).unwrap();
        let mut rerun = NoQuestions {
            env: env(&[("RAKAZO_STACK_OPENROUTER_API_KEY", "placeholder-key")]),
        };
        let restored = collect(
            &mut rerun,
            Some(&initial.owner_email),
            Some(initial.model_provider),
            Some(initial.memory),
            initial.memory_provider,
            &Secrets::default(),
            false,
        )
        .unwrap();
        assert_eq!(restored.model_key.unwrap().expose(), "placeholder-key");
        assert_eq!(restored.memory_provider, None);
        assert_eq!(restored.memory, Memory::On);
    }

    #[test]
    fn a_keyless_legacy_run_preserves_the_memory_preference_when_the_provider_returns() {
        for enabled in [Memory::On, Memory::Off] {
            let keyless = collect(
                &mut NoQuestions {
                    env: env(&[(PROVIDER_VAR, "none")]),
                },
                Some("owner@example.com"),
                Some(Choice::Shared(Provider::OpenAi)),
                Some(enabled),
                None,
                &Secrets::parse("OPENAI_API_KEY=placeholder-old"),
                false,
            )
            .unwrap();
            assert!(keyless.model_key.is_none() && keyless.memory_key.is_none());

            let restored = collect(
                &mut NoQuestions {
                    env: env(&[
                        (PROVIDER_VAR, "openai"),
                        ("RAKAZO_STACK_OPENAI_API_KEY", "placeholder-new"),
                    ]),
                },
                Some(&keyless.owner_email),
                Some(keyless.model_provider),
                Some(keyless.memory),
                keyless.memory_provider,
                &Secrets::default(),
                false,
            )
            .unwrap();
            assert_eq!(restored.model_key.unwrap().expose(), "placeholder-new");
            assert_eq!(restored.memory_provider, None);
            assert_eq!(restored.memory, enabled);
        }
    }

    #[test]
    fn memory_only_uses_the_providers_key_and_leaves_chat_to_rakazo() {
        for (provider, word) in [
            (Provider::OpenRouter, "openrouter-memory-only"),
            (Provider::OpenAi, "openai-memory-only"),
            (Provider::Gemini, "gemini-memory-only"),
            (Provider::Anthropic, "anthropic-memory-only"),
        ] {
            let saved = format!("{}=placeholder-saved\n", provider.key_name());
            let var = format!("RAKAZO_STACK_{}", provider.key_name());
            for (vars, recorded, expected) in [
                (
                    vec![(PROVIDER_VAR, word), (var.as_str(), "placeholder-new")],
                    None,
                    "placeholder-new",
                ),
                (
                    vec![],
                    Some(Choice::MemoryOnly(provider)),
                    "placeholder-saved",
                ),
            ] {
                let mut scripted = NoQuestions { env: env(&vars) };
                let answers = collect(
                    &mut scripted,
                    Some("owner@example.com"),
                    recorded,
                    None,
                    None,
                    &Secrets::parse(&saved),
                    false,
                )
                .unwrap();
                assert_eq!(answers.model_provider, Choice::None);
                assert!(answers.model_key.is_none());
                assert_eq!(answers.memory_provider, Some(provider));
                assert_eq!(answers.memory_key.unwrap().expose(), expected);
                assert_eq!(answers.memory, Memory::On);
            }
        }
    }

    #[test]
    fn a_bad_provider_or_key_is_invalid_input_that_is_never_quoted() {
        let mut unknown = NoQuestions {
            env: env(&[(PROVIDER_VAR, "placeholder-pasted-here")]),
        };
        let err = model(&mut unknown, None, "").unwrap_err();
        assert_eq!(err, InputError::UnknownProvider);
        assert!(!err.to_string().contains("placeholder-pasted-here"));

        let mut spaced = NoQuestions {
            env: env(&[("RAKAZO_STACK_OPENROUTER_API_KEY", "placeholder with spaces")]),
        };
        let err = model(&mut spaced, None, "").unwrap_err();
        assert_eq!(err, InputError::InvalidKey("OpenRouter"));
        assert!(!err.to_string().contains("placeholder"));

        let mut nothing = NoQuestions { env: env(&[]) };
        assert_eq!(
            model(&mut nothing, None, "OPENROUTER_API_KEY=\"quoted\"\n"),
            Err(InputError::InvalidSavedKey("OPENROUTER_API_KEY"))
        );
    }

    #[test]
    fn wizard_routes_chat_and_memory_credentials_independently() {
        for (chat, chat_key, memory, memory_key, independent, enabled) in [
            ("1", true, "5", true, Some(Provider::Gemini), Memory::On),
            ("2", true, "3", true, Some(Provider::OpenAi), Memory::On),
            ("1", true, "1", false, None, Memory::On),
            ("4", true, "6", false, None, Memory::Off),
            ("5", false, "2", true, Some(Provider::OpenAi), Memory::On),
            (
                "5",
                false,
                "1",
                true,
                Some(Provider::OpenRouter),
                Memory::On,
            ),
        ] {
            let mut input = vec!["", chat];
            if chat_key {
                input.push("placeholder-chat");
            }
            input.push(memory);
            if memory_key {
                input.push("placeholder-memory");
            }
            input.push("");
            let mut front = Wizard {
                prompt: Scripted::new(&input),
            };
            let answers = collect_owner(&mut front, Some("owner@example.com"), false).unwrap();
            assert_eq!(
                answers.model_key.as_ref().map(PastedKey::expose),
                chat_key.then_some("placeholder-chat")
            );
            assert_eq!(
                answers.memory_key.as_ref().map(PastedKey::expose),
                memory_key.then_some("placeholder-memory")
            );
            assert_eq!(answers.memory_provider, independent);
            assert_eq!(answers.memory, enabled);
            let menu = front
                .prompt
                .asked
                .iter()
                .find(|q| q.starts_with("Hindsight — Memory"))
                .unwrap();
            assert_eq!(menu.contains("same provider and API key"), chat_key);
            assert!(menu.ends_with("[1]: "));
        }
    }

    #[test]
    fn scoped_scripted_keys_survive_reruns_and_do_not_cross_providers() {
        let secrets = Secrets::parse(
            "OPENAI_API_KEY=placeholder-chat\nMEMORY_OPENAI_API_KEY=placeholder-memory\n",
        );
        let recorded = Some(Choice::Shared(Provider::OpenAi));
        let collect_with = |vars: &[(&str, &str)]| {
            collect(
                &mut NoQuestions { env: env(vars) },
                Some("owner@example.com"),
                recorded,
                Some(Memory::On),
                Some(Provider::OpenAi),
                &secrets,
                false,
            )
        };
        let kept = collect_with(&[]).unwrap();
        assert_eq!(kept.model_key.unwrap().expose(), "placeholder-chat");
        assert_eq!(kept.memory_key.unwrap().expose(), "placeholder-memory");

        let changed = collect_with(&[(MEMORY_PROVIDER_VAR, "gemini")]).unwrap();
        assert!(changed.memory_key.is_none());
        assert_eq!(changed.model_key.unwrap().expose(), "placeholder-chat");
        let changed = collect_with(&[
            (CHAT_PROVIDER_VAR, "anthropic"),
            ("RAKAZO_STACK_CHAT_API_KEY", "placeholder-new-chat"),
            (MEMORY_PROVIDER_VAR, "openai"),
            ("RAKAZO_STACK_MEMORY_API_KEY", "placeholder-new-memory"),
        ])
        .unwrap();
        assert_eq!(changed.model_key.unwrap().expose(), "placeholder-new-chat");
        assert_eq!(
            changed.memory_key.unwrap().expose(),
            "placeholder-new-memory"
        );
        assert_eq!(changed.model_provider, Choice::Shared(Provider::Anthropic));
        assert_eq!(changed.memory_provider, Some(Provider::OpenAi));
        assert_eq!(
            collect_with(&[(MEMORY_PROVIDER_VAR, "none")])
                .unwrap()
                .memory,
            Memory::Off
        );
        assert_eq!(
            collect_with(&[(MEMORY_VAR, "off")]).unwrap().memory,
            Memory::Off
        );
        assert_eq!(
            collect_with(&[(MEMORY_VAR, "bogus")]).unwrap_err(),
            InputError::UnknownMemory
        );
    }

    #[test]
    fn a_scoped_chat_selection_keeps_the_legacy_memory_inputs() {
        let mut front = NoQuestions {
            env: env(&[
                (CHAT_PROVIDER_VAR, "openrouter"),
                ("RAKAZO_STACK_CHAT_API_KEY", "placeholder-chat"),
                (PROVIDER_VAR, "openai-memory-only"),
                ("RAKAZO_STACK_OPENAI_API_KEY", "placeholder-memory"),
            ]),
        };
        let answers = collect_owner(&mut front, Some("owner@example.com"), false).unwrap();
        assert_eq!(answers.model_key.unwrap().expose(), "placeholder-chat");
        assert_eq!(answers.memory_provider, Some(Provider::OpenAi));
        assert_eq!(answers.memory_key.unwrap().expose(), "placeholder-memory");
    }

    #[test]
    fn a_legacy_memory_only_key_stays_out_of_chat_at_the_same_provider() {
        let vars = [
            (PROVIDER_VAR, "openrouter-memory-only"),
            (CHAT_PROVIDER_VAR, "openrouter"),
            ("RAKAZO_STACK_OPENROUTER_API_KEY", "placeholder-memory"),
        ];
        let mut front = NoQuestions { env: env(&vars) };
        let answers = collect_owner(&mut front, Some("owner@example.com"), false).unwrap();
        assert!(answers.model_key.is_none());
        assert_eq!(answers.memory_key.unwrap().expose(), "placeholder-memory");
        let saved = Secrets::parse("OPENROUTER_API_KEY=placeholder-saved-chat");
        let answers = collect(
            &mut front,
            Some("owner@example.com"),
            Some(Choice::default()),
            None,
            None,
            &saved,
            false,
        )
        .unwrap();
        assert_eq!(
            answers.model_key.unwrap().expose(),
            "placeholder-saved-chat"
        );
        assert_eq!(answers.memory_key.unwrap().expose(), "placeholder-memory");
    }

    #[test]
    fn legacy_memory_key_rotations_work_after_migration_even_while_disabled() {
        let saved = Secrets::parse("MEMORY_OPENAI_API_KEY=placeholder-old");
        for enabled in [Memory::On, Memory::Off] {
            for scoped in [None, Some("placeholder-scoped")] {
                let mut vars = vec![("RAKAZO_STACK_OPENAI_API_KEY", "placeholder-rotated")];
                if let Some(value) = scoped {
                    vars.push(("RAKAZO_STACK_MEMORY_API_KEY", value));
                }
                let mut front = NoQuestions { env: env(&vars) };
                let answers = collect(
                    &mut front,
                    Some("owner@example.com"),
                    Some(Choice::None),
                    Some(enabled),
                    Some(Provider::OpenAi),
                    &saved,
                    false,
                )
                .unwrap();
                assert!(answers.model_key.is_none());
                assert_eq!(
                    answers.memory_key.unwrap().expose(),
                    scoped.unwrap_or("placeholder-rotated")
                );
                assert!(!answers.memory_key_saved);
                assert_eq!(answers.memory, enabled);
            }
        }
    }

    #[test]
    fn a_legacy_explicit_switch_to_sharing_keeps_the_memory_key_before_and_after_migration() {
        for (recorded, independent, secrets) in [
            (
                Choice::MemoryOnly(Provider::OpenAi),
                None,
                "OPENAI_API_KEY=placeholder-saved",
            ),
            (
                Choice::None,
                Some(Provider::OpenAi),
                "MEMORY_OPENAI_API_KEY=placeholder-saved",
            ),
        ] {
            let mut front = NoQuestions {
                env: env(&[(PROVIDER_VAR, "openai")]),
            };
            let answers = collect(
                &mut front,
                Some("owner@example.com"),
                Some(recorded),
                Some(Memory::On),
                independent,
                &Secrets::parse(secrets),
                false,
            )
            .unwrap();
            assert_eq!(answers.model_key.unwrap().expose(), "placeholder-saved");
            assert!(answers.chat_key_saved);
            assert_eq!(answers.memory_provider, None);
            assert_eq!(answers.memory, Memory::On);
        }
    }

    #[test]
    fn a_scripted_first_run_without_chat_defaults_to_openrouter_for_memory() {
        let mut front = NoQuestions {
            env: env(&[
                (CHAT_PROVIDER_VAR, "none"),
                ("RAKAZO_STACK_MEMORY_API_KEY", "placeholder-memory"),
            ]),
        };
        let answers = collect_owner(&mut front, Some("owner@example.com"), false).unwrap();
        assert_eq!(answers.memory_provider, Some(Provider::OpenRouter));
        assert_eq!(answers.memory_key.unwrap().expose(), "placeholder-memory");
    }

    #[test]
    fn enter_on_disable_memory_matches_its_number_when_chat_is_removed() {
        for answer in ["", "5"] {
            let mut front = Wizard {
                prompt: Scripted::new(&["", "5", answer, ""]),
            };
            let answers = collect(
                &mut front,
                Some("owner@example.com"),
                Some(anthropic()),
                Some(Memory::On),
                None,
                &Secrets::parse(SAVED),
                false,
            )
            .unwrap();
            assert!(front.prompt.asked[2].ends_with("Choose a provider [5]: "));
            assert_eq!(answers.memory, Memory::Off);
        }
    }

    #[test]
    fn wizard_keeps_saved_choices_and_keys_on_enter() {
        let secrets = Secrets::parse(
            "ANTHROPIC_API_KEY=placeholder-saved\nMEMORY_OPENAI_API_KEY=placeholder-independent",
        );
        for (recorded, independent, enabled, prompts) in [
            (anthropic(), None, Memory::On, 5),
            (anthropic(), Some(Provider::OpenAi), Memory::On, 6),
            (Choice::MemoryOnly(Provider::Anthropic), None, Memory::On, 5),
            (
                Choice::MemoryOnly(Provider::Anthropic),
                None,
                Memory::Off,
                4,
            ),
        ] {
            let mut front = Wizard {
                prompt: Scripted::new(&vec![""; prompts]),
            };
            let answers = collect(
                &mut front,
                Some("owner@example.com"),
                Some(recorded),
                Some(enabled),
                independent,
                &secrets,
                false,
            )
            .unwrap();
            assert_eq!(front.prompt.asked.len(), prompts);
            assert_eq!(
                answers.model_provider.chat_provider(),
                recorded.chat_provider()
            );
            assert_eq!(answers.memory, enabled);
            let expected = if matches!(recorded, Choice::MemoryOnly(_)) {
                Some("placeholder-saved")
            } else {
                independent.map(|_| "placeholder-independent")
            };
            assert_eq!(answers.memory_key.as_ref().map(PastedKey::expose), expected);
            assert_eq!(
                answers.model_key.as_ref().map(PastedKey::expose),
                recorded.chat_provider().map(|_| "placeholder-saved")
            );
        }
    }

    const SAVED_COMPOSIO: &str = "COMPOSIO_API_KEY=placeholder-saved\n";

    fn composio_answer(
        front: &mut dyn FrontEnd,
        secrets: &str,
    ) -> Result<Option<String>, InputError> {
        let answers = collect(
            front,
            Some("owner@example.com"),
            Some(Choice::None),
            None,
            None,
            &Secrets::parse(secrets),
            false,
        )?;
        Ok(answers.composio_key.map(|key| key.expose().to_string()))
    }

    #[test]
    fn a_scripted_run_takes_the_composio_key_from_the_environment_first() {
        let mut nothing = NoQuestions { env: env(&[]) };
        assert_eq!(composio_answer(&mut nothing, ""), Ok(None));
        assert_eq!(
            composio_answer(&mut nothing, "COMPOSIO_API_KEY=\n"),
            Ok(None)
        );
        assert_eq!(
            composio_answer(&mut nothing, SAVED_COMPOSIO),
            Ok(Some("placeholder-saved".into()))
        );

        let mut given = NoQuestions {
            env: env(&[("RAKAZO_STACK_COMPOSIO_API_KEY", "placeholder-new")]),
        };
        assert_eq!(
            composio_answer(&mut given, SAVED_COMPOSIO),
            Ok(Some("placeholder-new".into()))
        );

        let mut spaced = NoQuestions {
            env: env(&[("RAKAZO_STACK_COMPOSIO_API_KEY", "placeholder with spaces")]),
        };
        let err = composio_answer(&mut spaced, "").unwrap_err();
        assert_eq!(err, InputError::InvalidKey("Composio"));
        assert!(!err.to_string().contains("placeholder"));

        let err = composio_answer(&mut nothing, "COMPOSIO_API_KEY=$placeholder\n").unwrap_err();
        assert_eq!(err, InputError::InvalidSavedKey("COMPOSIO_API_KEY"));
        assert!(!err.to_string().contains("placeholder"));
    }

    #[test]
    fn the_wizard_keeps_a_saved_composio_key_on_enter_and_takes_a_pasted_one() {
        let mut keep = Wizard {
            prompt: Scripted::new(&["", "", "", ""]),
        };
        assert_eq!(
            composio_answer(&mut keep, SAVED_COMPOSIO),
            Ok(Some("placeholder-saved".into()))
        );
        assert_eq!(
            keep.prompt.asked[3],
            "Composio project API key: set, press Enter to keep, or paste a new one: "
        );

        let mut paste = Wizard {
            prompt: Scripted::new(&["", "", "", " placeholder-new "]),
        };
        assert_eq!(
            composio_answer(&mut paste, SAVED_COMPOSIO),
            Ok(Some("placeholder-new".into()))
        );

        let mut blank = Wizard {
            prompt: Scripted::new(&["", "", "", ""]),
        };
        assert_eq!(composio_answer(&mut blank, ""), Ok(None));

        let mut quoted = Wizard {
            prompt: Scripted::new(&["", "", "", "\"placeholder\""]),
        };
        assert_eq!(
            composio_answer(&mut quoted, ""),
            Err(InputError::InvalidKey("Composio"))
        );
    }
}

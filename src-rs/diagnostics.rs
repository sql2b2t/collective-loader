use crate::launcher::{current_arch, current_os, fabric_mod_id, os_version, read_log_tail};
use crate::modrinth::{list_installed_content, ContentKind};
use regex::Regex;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone)]
pub struct ReportSource {
    pub minecraft: String,
    pub profile_root: PathBuf,
    pub log: PathBuf,
    pub java_major: Option<u32>,
    pub username: String,
    pub isolated: bool,
    pub finding: Option<Finding>,
}

impl ReportSource {
    pub fn diagnose(mut self, error: &str) -> Self {
        self.finding = Some(analyze(error, &read_log_tail(&self.log, 350)));
        self
    }
    pub fn format(&self, error: &str) -> String {
        let java = self
            .java_major
            .map_or_else(|| "не определена".into(), |major| major.to_string());
        let mut report = format!(
            "Collective Loader {}\nMinecraft {}\nJava {}\nОС {} {} ({})\n",
            env!("CARGO_PKG_VERSION"),
            self.minecraft,
            java,
            current_os(),
            os_version(),
            current_arch(),
        );
        if let Some(f) = &self.finding {
            let _ = writeln!(report, "Предварительный вывод — {}", f.title);
        }
        if self.isolated {
            report.push_str("Пробный запуск в отдельном каталоге\n");
        }
        if let Ok(items) =
            list_installed_content(&self.profile_root, &self.minecraft, ContentKind::Mod)
        {
            let _ = writeln!(report, "\nМоды");
            let mut hidden = 0;
            for item in items {
                let Some(id) = fabric_mod_id(&item.path).filter(|id| safe_identifier(id)) else {
                    hidden += 1;
                    continue;
                };
                let version = if safe_identifier(&item.version) {
                    &item.version
                } else {
                    "?"
                };
                let state = if item.enabled {
                    ""
                } else {
                    " (отключён)"
                };
                let _ = writeln!(report, "- {id} {version}{state}");
            }
            if hidden != 0 {
                let _ = writeln!(report, "Моды без распознанных метаданных: {hidden}");
            }
        }
        let tail = read_log_tail(&self.log, 100);
        let excerpt = safe_excerpt(error.lines().chain(tail.lines()), &self.username);
        if !excerpt.is_empty() {
            let _ = writeln!(report, "\nДиагностика\n{excerpt}");
        }
        report
    }
}

fn safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'+'))
}

fn safe_excerpt<'a>(lines: impl Iterator<Item = &'a str>, username: &str) -> String {
    static ADDRESS: OnceLock<Regex> = OnceLock::new();
    let address = ADDRESS.get_or_init(|| {
        Regex::new(r"(?i)\b(?:\d{1,3}\.){3}\d{1,3}\b|(?:[0-9a-f]{0,4}:){2,}[0-9a-f]{0,4}|@")
            .unwrap()
    });
    let player = if username.is_empty() {
        None
    } else {
        Regex::new(&format!(r"(?i)\b{}\b", regex::escape(username))).ok()
    };
    lines
        .filter(|line| !is_chat(line))
        .filter_map(|line| {
            // Keep diagnostic messages rather than chat, commands or raw log headers.
            let body = line
                .rsplit_once("]: ")
                .map_or(line, |(_, body)| body)
                .trim();
            let lower = body.to_ascii_lowercase();
            if ![
                "error",
                "exception",
                "caused by",
                "failed",
                "ошибк",
                "сбой",
                "не удалось",
                "вылетел",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
                || [
                    "/",
                    "\\",
                    "token",
                    "authorization",
                    "password",
                    "session",
                    "secret",
                    "парол",
                    "[chat]",
                ]
                .iter()
                .any(|marker| lower.contains(marker))
                || address.is_match(body)
            {
                return None;
            }
            let sanitized = player.as_ref().map_or_else(
                || body.into(),
                |pattern| pattern.replace_all(body, "[игрок]"),
            );
            Some(sanitized.chars().take(350).collect::<String>())
        })
        .take(24)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_excerpt_hides_local_paths_tokens_addresses_and_player_name() {
        let lines = [
            "[Render thread/ERROR]: IllegalStateException for TestPlayer",
            "[Render thread/ERROR]: Failed at /home/TestPlayer/config",
            r"Error: C:\Users\TestPlayer\game",
            "Error: accessToken=example",
            "Error at 203.0.113.1",
            "[CHAT] hello",
        ];
        assert_eq!(
            safe_excerpt(lines.into_iter(), "TestPlayer"),
            "IllegalStateException for [игрок]"
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Settings,
    Mods,
    Files,
    Graphics,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub title: &'static str,
    pub advice: String,
    pub action: Action,
}

pub(crate) fn is_chat(line: &str) -> bool {
    static CHAT: OnceLock<Regex> = OnceLock::new();
    CHAT.get_or_init(|| Regex::new(r"(?i)\[(?:system )?chat\]").unwrap())
        .is_match(line)
}

pub(crate) fn thread_failure(lower: &str) -> bool {
    lower.contains("unable to create native thread")
        || lower.contains("unable to create new native thread")
        || lower.contains("не удалось создать нативный поток")
}

pub fn analyze(error: &str, tail: &str) -> Finding {
    use Action::*;
    let text = error
        .lines()
        .chain(tail.lines())
        .filter(|line| !is_chat(line))
        .collect::<Vec<_>>()
        .join("\n");
    let lower = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let hint = |action, title, advice: &str| Finding {
        title,
        action,
        advice: advice.to_owned(),
    };
    // A native-thread failure is a process/thread limit problem, even when the
    // same report also contains the generic OutOfMemoryError label.
    if thread_failure(&lower) {
        return hint(Settings,"Не удалось создать поток Java","Закрой другие приложения и уменьши число потоков, создаваемых Java или модами. Проверь свободную память и системный лимит потоков.");
    }
    if has(&[
        "could not reserve enough space",
        "insufficient memory",
        "native memory allocation",
        "не хватило памяти системы",
        "out of memory error (os",
    ]) {
        return hint(Settings,"Недостаточно системной памяти","Закрой другие приложения и уменьши память Java. Проверь, сколько свободной памяти осталось в системе.");
    }
    if has(&[
        "java heap space",
        "gc overhead limit exceeded",
        "не хватило памяти: увеличь",
    ]) {
        return hint(Settings,"Переполнена память Java","Увеличь выделенную память на 512–1024 МБ, если хватает свободной ОЗУ. При повторном сбое проверь моды и ресурспаки.");
    }
    if let Some(finding) = text.lines().find_map(fabric_finding) {
        return finding;
    }
    if has(&[
        "unsupportedclassversionerror",
        "нужна java",
        "java не запускается",
        "не найдена java",
        "выбери исполняемый файл java",
    ]) {
        return hint(Settings,"Проверь версию Java","Выбери автопоиск Java или укажи совместимую версию вручную. У модов требования могут быть выше, чем у игры.");
    }
    if has(&[
        "unrecognized vm option",
        "unrecognized option:",
        "invalid maximum heap size",
        "multiple garbage collectors",
        "незакрытая кавычка",
    ]) {
        return hint(
            Settings,
            "Ошибка параметров JVM",
            "Проверь дополнительные аргументы Java, размер памяти и выбранный сборщик мусора.",
        );
    }
    if has(&[
        "glfw error 65542",
        "glfw error 65543",
        "opengl is not supported",
        "pixel format not accelerated",
        "проблему видеодрайвера",
    ]) {
        return hint(
            Graphics,
            "Не удалось запустить графику",
            "Проверь драйвер видеокарты и поддержку OpenGL. Повтори запуск без шейдеров.",
        );
    }
    if has(&[
        "no space left on device",
        "not enough space on the disk",
        "недостаточно места",
    ]) {
        return hint(Unknown,"Закончилось место на диске","Освободи место на диске с игрой и в каталоге временных файлов, затем повтори операцию.");
    }
    if has(&[
        "duplicate mods",
        "duplicate mod id",
        "дублирует встроенный мод",
        "конфликтует со встроенным",
    ]) {
        return hint(Mods,"Найден дубликат мода","Оставь одну совместимую версию. Отключи пользовательский дубликат во вкладке «Установленные».");
    }
    if has(&[
        "incompatible mods found",
        "mod resolution encountered",
        "modresolutionexception",
        "incompatible mod set",
    ]) {
        return hint(Mods,"Fabric не смог подобрать набор модов","Открой подробности и проверь требования Fabric. Проверь зависимости и отключённые библиотеки.");
    }
    let (_, suspects) = crate::launcher::summarize_crash(&text, false);
    if has(&[
        "mixinapplyerror",
        "mixin apply for mod",
        "mixintransformererror",
        "вероятная причина — мод",
        "provided by '",
        "could not execute entrypoint",
    ]) {
        let detail = if suspects.is_empty() {
            String::new()
        } else {
            format!("В журнале упомянуты {}. ", suspects.join(", "))
        };
        return hint(Mods,"Возможен сбой мода",&format!("{detail}Сравни с запуском без пользовательских модов. Упоминание в стеке само по себе не доказывает причину."));
    }
    if has(&[
        "sha-256",
        "sha-1",
        "checksum",
        "повреждён",
        "не хватает метаданных",
        "для офлайн-запуска",
        "zip end header not found",
    ]) {
        return hint(Files,"Проверь файлы игры","Восстанови встроенные файлы с подключением к сети. Пользовательские моды проверяй отдельно.");
    }
    hint(Unknown,"Причина не определена","Проверь журнал запуска. Если сбой повторяется, сравни с запуском в отдельной папке без пользовательских модов.")
}

fn fabric_finding(line: &str) -> Option<Finding> {
    static RULE: OnceLock<Regex> = OnceLock::new();
    let re = RULE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)\bmod '(.{1,100}?)'(?: \(([\w.-]+)\))? .*?",
            r"(requires|is incompatible with|breaks|conflicts with) ",
            r"(?:(.{1,170}?) of )?(?:mod )?(?:'(.{1,100}?)'|([\w.-]+))",
            r"(?: \(([\w.-]+)\))?"
        ))
        .unwrap()
    });
    let c = re.captures(line)?;
    let field = |idx| c.get(idx).map_or("", |m| m.as_str());
    let label = |name: &str, id: &str| {
        if id.is_empty() || name.eq_ignore_ascii_case(id) {
            format!("«{name}»")
        } else {
            format!("«{name}» ({id})")
        }
    };
    let source = label(&c[1], field(2));
    let name = c.get(5).or_else(|| c.get(6))?.as_str();
    let id = field(7);
    let version = fabric_version(field(4));
    let target = format!("{}{}", label(name, id), version);
    let suffix = line[c.get(0)?.end()..].to_ascii_lowercase();
    let (action, title, advice) = if !c[3].eq_ignore_ascii_case("requires") {
        (Action::Mods, "Конфликт модов", format!("Мод {source} несовместим с {target}. Отключи один из модов или подбери другую версию."))
    } else if [id, name].iter().any(|v| {
        matches!(
            v.to_ascii_lowercase().as_str(),
            "java" | "openjdk" | "openjdk 64-bit server vm"
        )
    }) {
        (
            Action::Settings,
            "Для мода нужна другая Java",
            format!(
                "Мод {source} требует Java{version}. Выбери совместимую Java в настройках запуска."
            ),
        )
    } else if [id, name]
        .iter()
        .any(|v| v.eq_ignore_ascii_case("minecraft"))
    {
        (
            Action::Mods,
            "Другая версия Minecraft",
            format!("Мод {source} требует Minecraft{version}. Подбери версию мода для этой игры."),
        )
    } else if suffix.contains("missing") || suffix.contains("not installed") {
        (
            Action::Mods,
            "Не хватает зависимости",
            format!("Мод {source} требует {target}. Установи или включи эту зависимость."),
        )
    } else {
        (
            Action::Mods,
            "Не подходит версия зависимости",
            format!("Мод {source} требует {target}. Установи совместимую версию зависимости."),
        )
    };
    Some(Finding {
        action,
        title,
        advice,
    })
}

fn fabric_version(rule: &str) -> String {
    match rule {
        "" => String::new(),
        "any version" => " любой версии".into(),
        _ => {
            let version = rule
                .trim_start_matches("version ")
                .replace(" or later", " или новее")
                .replace(" or earlier", " или более ранней")
                .replace("between ", "от ")
                .replace(" (inclusive)", " включительно")
                .replace(" (exclusive)", " (не включительно)")
                .replace(" and ", " до ")
                .replace(" or version ", " или ");
            format!(" версии {version}")
        }
    }
}

#[cfg(test)]
mod finding_tests {
    use super::*;
    #[test]
    fn fabric_explains_both_sides() {
        let f=analyze("","- Mod 'Extra' (extra) 1 requires version 3 or later of mod 'API' (api), but only the wrong version is present: 2!");
        assert_eq!(f.action, Action::Mods);
        assert!(f.advice.contains("Extra") && f.advice.contains("API") && f.advice.contains('3'));
        assert!(analyze(
            "Mod 'One' (one) 1 requires any version of mod 'Two' (two), which is missing!",
            ""
        )
        .title
        .contains("хватает"));
        assert!(analyze(
            "Mod 'One' (one) 1 is incompatible with any version of mod 'Two' (two)!",
            ""
        )
        .advice
        .contains("Two"));
    }
    #[test]
    fn memory_advice_and_unknown_are_distinct() {
        assert!(analyze("OutOfMemoryError: Java heap space", "")
            .advice
            .contains("Увеличь"));
        assert!(
            analyze("OutOfMemoryError: unable to create native thread", "")
                .advice
                .contains("уменьши")
        );
        assert_eq!(analyze("code 1", "").action, Action::Unknown);
        assert_eq!(
            analyze("UnsupportedClassVersionError", "").action,
            Action::Settings
        );
        assert_eq!(analyze("GLFW error 65542", "").action, Action::Graphics);
    }

    #[test]
    fn fabric_runtime_requirements_keep_mod_and_version() {
        let java = analyze("Incompatible mods found!", "Mod 'Extra' (extra_mod) 1 requires version 21 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 17!");
        let with_exception = analyze("UnsupportedClassVersionError", "Mod 'Extra' (extra_mod) 1 requires version 21 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 17!");
        assert!(
            with_exception.advice.contains("extra_mod") && with_exception.advice.contains("21")
        );
        assert_eq!(java.action, Action::Settings);
        assert!(
            java.advice.contains("extra_mod") && java.advice.contains("Java версии 21 или новее")
        );
        let game = analyze("", "Mod 'Extra' (extra_mod) 1 requires version 1.21.4 of 'Minecraft' (minecraft), but only the wrong version is present: 1.21!");
        assert_eq!(game.action, Action::Mods);
        assert!(game.advice.contains("Extra") && game.advice.contains("Minecraft версии 1.21.4"));
    }

    #[test]
    fn fabric_rules_are_localized() {
        let missing = analyze("", "Mod 'Tools' (tools) 1 requires any version of mod 'API' (fabric-api), which is missing!");
        assert!(missing.advice.contains("«API» (fabric-api) любой версии"));
        let conflict = analyze(
            "",
            "Mod 'Tools' (tools) 1 breaks version 4 or earlier of mod 'API' (fabric-api)!",
        );
        assert_eq!(conflict.title, "Конфликт модов");
        assert!(
            conflict.advice.contains("Tools")
                && conflict.advice.contains("fabric-api")
                && conflict.advice.contains("4 или более ранней")
        );
    }

    #[test]
    fn chat_is_ignored_before_classification_and_redaction() {
        let chat = "[CHAT] [user]: java.lang.OutOfMemoryError: Java heap space\n[chat] Mod 'A' requires any version of mod 'B', which is missing!\n[CHAT] Mixin apply for mod fake";
        assert_eq!(analyze("code 1", chat).action, Action::Unknown);
        assert!(safe_excerpt(chat.lines(), "").is_empty());
        assert_eq!(
            crate::launcher::summarize_crash(chat, false),
            (vec![], vec![])
        );
    }

    #[test]
    fn crash_summary_matches_memory_diagnosis() {
        for reason in [
            "unable to create native thread",
            "unable to create new native thread",
        ] {
            let error = format!("java.lang.OutOfMemoryError: {reason}");
            let summary = crate::launcher::summarize_crash(&error, false).0.join(" ");
            assert!(summary.contains("поток") && !summary.contains("увеличь"));
            assert!(analyze(&summary, "").title.contains("поток"));
            let native = format!("# There is insufficient memory for the Java Runtime Environment to continue.\n{error}");
            let native_summary = crate::launcher::summarize_crash(&native, true).0.join(" ");
            assert!(
                native_summary.contains("поток")
                    && !native_summary.contains("уменьши выделенную память")
            );
        }
        let summary =
            crate::launcher::summarize_crash("java.lang.OutOfMemoryError: Java heap space", false)
                .0;
        assert!(summary.join(" ").contains("увеличь"));
        assert_eq!(
            analyze("java.lang.OutOfMemoryError", "").action,
            Action::Unknown
        );
    }
}

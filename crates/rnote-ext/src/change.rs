//! Writes a changed `config.ts` for the owner. Its text may run only when the scripts before
//! the change were allowed, or when there were none.

use std::slice;

use rnote_client::safe_fs::{RNOTE_DIR, open_rnote_dir_nofollow};
use rnote_client::script::{
    CONFIG_CHANGED, ConfigChange, ConfigScope, EXT_CONFIG_FILE, ExtError, check_config_base,
    check_config_size, no_config_write, write_config, write_global_config,
};
use rnote_client::trust::Since;
use rnote_core::Hash;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{CatchResultExt, CaughtError, Context, Ctx, Module, Runtime};

use crate::discover::{hash_scripts, read_vault_scripts};
use crate::runtime::{JS_MEMORY_LIMIT, JS_STACK_LIMIT, ModuleFiles};
use crate::server::ServerConfig;
use crate::ts::strip_typescript_module;

const NOT_ALLOWED: &str = "The answer about the scripts of this vault changed, so nothing was written. Allow them and try it again.";

/// Gives the hash of the new file, or why the file stays as it was.
pub(crate) fn change_config(config: &ServerConfig, change: &ConfigChange) -> Result<Hash, String> {
    check_config_size(&change.text)?;
    match change.scope {
        ConfigScope::Vault => change_vault(config, change, Before::read(config)?)?,
        ConfigScope::Global => change_global(config, change)?,
    }
    Ok(rnote_core::hash(change.text.as_bytes()))
}

/// The vault as it was when the change came. The new text may run only next to these scripts.
struct Before {
    since: Since,
    scripts: ModuleFiles,
}

impl Before {
    fn read(config: &ServerConfig) -> Result<Self, String> {
        // In this order, so that the answer is not newer than the scripts that it is about.
        let since = config
            .code
            .since(&config.root, config.code.epoch())
            .map_err(no_config_write)?;
        let scripts = read_vault_scripts(&config.root).map_err(no_config_write)?;
        Ok(Self { since, scripts })
    }
}

fn change_vault(
    config: &ServerConfig,
    change: &ConfigChange,
    before: Before,
) -> Result<(), String> {
    let (root, code) = (&config.root, &config.code);
    let Before { since, mut scripts } = before;
    let path = root.join(RNOTE_DIR).join(EXT_CONFIG_FILE);
    let old = scripts.files.get(&path);
    if old.map(|text| rnote_core::hash(text.as_bytes())) != change.base {
        return Err(CONFIG_CHANGED.into());
    }
    let dir = open_rnote_dir_nofollow(root, false).map_err(no_config_write)?;
    match &dir {
        Some(dir) => check_config_base(dir, EXT_CONFIG_FILE, change).map_err(no_config_write)?,
        None if change.base.is_some() => return Err(CONFIG_CHANGED.into()),
        None => {}
    }
    compile(&change.text)?;

    let from = (!scripts.files.is_empty()).then(|| hash_scripts(root, &scripts));
    if from.map_or(change.is_new, |from| code.allows(root, &from)) {
        scripts.files.insert(path, change.text.clone());
        let new = hash_scripts(root, &scripts);
        code.follow(root, &new, from.as_ref().map(slice::from_ref), since)
            .map_err(no_config_write)?;
        if !code.allows(root, &new) {
            return Err(NOT_ALLOWED.into());
        }
    }

    let dir = match dir {
        Some(dir) => dir,
        None => open_rnote_dir_nofollow(root, true)
            .map_err(no_config_write)?
            .ok_or_else(|| no_config_write(ExtError::Io(format!("cannot open {RNOTE_DIR}"))))?,
    };
    write_config(&dir, EXT_CONFIG_FILE, change)
}

fn change_global(config: &ServerConfig, change: &ConfigChange) -> Result<(), String> {
    let Some(folder) = &config.global_dir else {
        return Err("There is no config folder for your own config.ts.".into());
    };
    compile(&change.text)?;
    write_global_config(folder, change)
}

/// Finds each import, as the check is only about the text of the config.
struct AnyModule;

impl Resolver for AnyModule {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        _base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        Ok(name.to_string())
    }
}

impl Loader for AnyModule {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, rquickjs::module::Declared>> {
        Module::declare(ctx.clone(), name, "")
    }
}

/// Compiles `text` and runs nothing of it.
fn compile(text: &str) -> Result<(), String> {
    let failed = |e: rquickjs::Error| format!("rnote cannot check config.ts: {e}.");
    let runtime = Runtime::new().map_err(failed)?;
    runtime.set_memory_limit(JS_MEMORY_LIMIT);
    runtime.set_max_stack_size(JS_STACK_LIMIT);
    runtime.set_loader(AnyModule, AnyModule);
    let context = Context::full(&runtime).map_err(failed)?;
    let code = strip_typescript_module(text);
    context.with(|ctx| {
        let made = Module::declare(ctx.clone(), EXT_CONFIG_FILE, code).catch(&ctx);
        made.map(|_| ()).map_err(|e| match e {
            CaughtError::Exception(e) => {
                let why = e.message().unwrap_or_default();
                // The stack of a text that does not compile is one place: `at config.ts:3:11`.
                let stack = e.stack().unwrap_or_default();
                let place = stack.split_once(&format!("{EXT_CONFIG_FILE}:"));
                match place.and_then(|(_, place)| place.split(':').next()) {
                    Some(line) => format!("config.ts has an error in line {line}: {why}."),
                    None => format!("config.ts has an error: {why}."),
                }
            }
            e => format!("config.ts has an error: {e}."),
        })
    })
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::sync::Arc;

    use rnote_client::script::MAX_MODULE_BYTES;
    use rnote_client::trust::{CodeTrust, CommandTrust};
    use tempfile::TempDir;

    use super::*;
    use crate::EngineVault;
    use crate::discover::discover_extensions;

    const OLD: &str = "export default function* () {}\n";
    const NEW: &str = "export default function* () { yield* 1; }\n";

    struct Place {
        dir: TempDir,
        config: ServerConfig,
    }

    impl Place {
        /// A vault with these files in `.rnote`.
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("vault");
            fs::create_dir(&root).unwrap();
            let config = ServerConfig {
                root,
                global_dir: Some(dir.path().join("mine")),
                code: CodeTrust::new(Some(dir.path().join("code.json"))),
                network: None,
                commands: CommandTrust::default(),
                home: None,
                state_dir: None,
                vault: Arc::new(EngineVault::new("v".into())),
            };
            let place = Self { dir, config };
            for (name, text) in files {
                place.put(name, text);
            }
            place
        }

        fn path(&self, name: &str) -> PathBuf {
            self.config.root.join(RNOTE_DIR).join(name)
        }

        fn put(&self, name: &str, text: &str) {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn code(&self) -> Hash {
            let found = discover_extensions(&self.config.root, None).unwrap();
            found.vault_code.expect("the vault has scripts")
        }

        /// The scripts that are there now may run.
        fn runs(&self) -> bool {
            self.config.code.allows(&self.config.root, &self.code())
        }

        fn allow(&self) {
            let code = self.code();
            self.config.code.allow(&self.config.root, &code).unwrap();
        }

        fn text(&self) -> String {
            fs::read_to_string(self.path(EXT_CONFIG_FILE)).unwrap()
        }

        fn change(&self, base: Option<&str>, text: &str) -> Result<Hash, String> {
            change_config(&self.config, &vault(base, text))
        }
    }

    fn vault(base: Option<&str>, text: &str) -> ConfigChange {
        ConfigChange {
            scope: ConfigScope::Vault,
            base: base.map(|text| rnote_core::hash(text.as_bytes())),
            is_new: base.is_none(),
            text: text.into(),
        }
    }

    fn global(base: Option<&str>, text: &str) -> ConfigChange {
        ConfigChange {
            scope: ConfigScope::Global,
            ..vault(base, text)
        }
    }

    #[test]
    fn an_error_names_its_line() {
        for (text, want) in [
            ("a b", "config.ts has an error in line 1: expecting ';'."),
            (
                "interface A {\n  a: string;\n}\nconst a: string = ;",
                "config.ts has an error in line 4: unexpected token in expression: ';'.",
            ),
            (
                "\u{feff}let a;\r\nlet a;",
                "config.ts has an error in line 2: invalid redefinition of global identifier.",
            ),
        ] {
            assert_eq!(compile(text).unwrap_err(), want);
        }
        assert!(compile(&"(".repeat(100_000)).is_err());
        // Nothing runs, so neither the loop nor the import matters.
        compile("import { a } from './gone';\nwhile (true) {}\nexport default a;").unwrap();
    }

    #[test]
    fn allowed_stays_allowed_and_the_rest_stays_as_it_was() {
        let lib = [("config.ts", OLD), ("lib/x.ts", "export const x = 1;")];
        let p = Place::new(&lib);
        p.allow();
        let hash = p.change(Some(OLD), NEW).unwrap();
        assert_eq!(hash, rnote_core::hash(NEW.as_bytes()));
        assert_eq!((p.text().as_str(), p.runs()), (NEW, true));
        p.put("lib/x.ts", "export const x = 2;");
        assert!(!p.runs());

        let p = Place::new(&lib);
        p.change(Some(OLD), NEW).unwrap();
        assert_eq!((p.text().as_str(), p.runs()), (NEW, false));
        assert!(!p.dir.path().join("code.json").exists());

        let p = Place::new(&lib);
        p.config.code.allow_always(&p.config.root).unwrap();
        p.change(Some(OLD), NEW).unwrap();
        assert!(p.runs());

        // A first config next to a helper that the user did not allow.
        let p = Place::new(&lib[1..]);
        p.change(None, NEW).unwrap();
        assert!(!p.runs());
    }

    #[test]
    fn the_first_config_of_a_vault_with_no_scripts_may_run() {
        for files in [&[][..], &[("notes.md", "a")], &[("lib/x.d.ts", "")]] {
            let p = Place::new(files);
            p.change(None, NEW).unwrap();
            assert_eq!((p.text().as_str(), p.runs()), (NEW, true));
            // Exactly this text.
            p.put("config.ts", OLD);
            assert!(!p.runs());
        }
    }

    #[test]
    fn a_text_of_someone_else_is_not_a_first_config() {
        let p = Place::new(&[]);
        let change = ConfigChange {
            is_new: false,
            ..vault(None, NEW)
        };
        change_config(&p.config, &change).unwrap();
        assert_eq!((p.text().as_str(), p.runs()), (NEW, false));
    }

    #[test]
    fn what_changes_after_the_read_is_not_allowed() {
        let p = Place::new(&[("config.ts", OLD), ("lib/x.ts", "export const x = 1;")]);
        p.allow();
        let before = Before::read(&p.config).unwrap();
        p.put("lib/x.ts", "export const x = 2;");
        change_vault(&p.config, &vault(Some(OLD), NEW), before).unwrap();
        assert_eq!((p.text().as_str(), p.runs()), (NEW, false));

        let p = Place::new(&[]);
        let before = Before::read(&p.config).unwrap();
        p.put("lib/x.ts", "export const x = 2;");
        change_vault(&p.config, &vault(None, NEW), before).unwrap();
        assert!(!p.runs());

        // The config itself, before the read and after it.
        let p = Place::new(&[("config.ts", OLD)]);
        p.allow();
        let before = Before::read(&p.config).unwrap();
        p.put("config.ts", "// other");
        let change = vault(Some("// other"), NEW);
        assert_eq!(
            change_vault(&p.config, &change, before),
            Err(CONFIG_CHANGED.into())
        );
        assert_eq!(p.change(Some(OLD), NEW), Err(CONFIG_CHANGED.into()));
        assert_eq!(p.change(None, NEW), Err(CONFIG_CHANGED.into()));
        assert_eq!(p.text(), "// other");
        fs::remove_file(p.path("config.ts")).unwrap();
        assert_eq!(p.change(Some(OLD), NEW), Err(CONFIG_CHANGED.into()));
        assert!(!p.path("config.ts").exists());
    }

    #[test]
    fn the_write_looks_at_the_file_again() {
        let p = Place::new(&[("config.ts", "// other")]);
        let dir = open_rnote_dir_nofollow(&p.config.root, false)
            .unwrap()
            .unwrap();
        let done = write_config(&dir, EXT_CONFIG_FILE, &vault(Some(OLD), NEW));
        assert_eq!(done, Err(CONFIG_CHANGED.into()));
        let done = write_config(&dir, EXT_CONFIG_FILE, &vault(None, NEW));
        assert_eq!(done, Err(CONFIG_CHANGED.into()));
        assert_eq!(p.text(), "// other");
    }

    #[test]
    fn an_answer_taken_back_in_between_wins() {
        let p = Place::new(&[("config.ts", OLD)]);
        p.allow();
        let before = Before::read(&p.config).unwrap();
        // Another process, such as the app.
        let app = CodeTrust::new(Some(p.dir.path().join("code.json")));
        app.revoke(&p.config.root).unwrap();
        change_vault(&p.config, &vault(Some(OLD), NEW), before).unwrap();
        assert!(!p.runs());

        let p = Place::new(&[]);
        let before = Before::read(&p.config).unwrap();
        let app = CodeTrust::new(Some(p.dir.path().join("code.json")));
        app.revoke(&p.config.root).unwrap();
        let done = change_vault(&p.config, &vault(None, NEW), before);
        assert_eq!(done, Err(NOT_ALLOWED.into()));
        assert!(!p.path("config.ts").exists());
    }

    #[test]
    fn a_refused_text_changes_nothing() {
        let p = Place::new(&[("config.ts", OLD)]);
        p.allow();
        let answers = fs::read(p.dir.path().join("code.json")).unwrap();
        let why = p.change(Some(OLD), "export default 1 +;").unwrap_err();
        assert!(why.starts_with("config.ts has an error in line 1"), "{why}");
        let large = format!("//{}", "a".repeat(MAX_MODULE_BYTES));
        assert!(p.change(Some(OLD), &large).is_err());
        assert_eq!(p.text(), OLD);
        assert_eq!(fs::read(p.dir.path().join("code.json")).unwrap(), answers);

        // Answers that cannot be read allow nothing.
        fs::write(p.dir.path().join("code.json"), "not json").unwrap();
        assert!(p.change(Some(OLD), NEW).is_err());
        assert_eq!(p.text(), OLD);
    }

    #[test]
    fn a_link_in_the_vault_is_never_followed() {
        let p = Place::new(&[("lib/x.ts", "")]);
        let out = p.dir.path().join("out.ts");
        fs::write(&out, OLD).unwrap();
        symlink(&out, p.path("config.ts")).unwrap();
        for base in [None, Some(OLD)] {
            assert!(p.change(base, NEW).is_err());
        }
        let p = Place::new(&[]);
        let elsewhere = p.dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, p.config.root.join(RNOTE_DIR)).unwrap();
        assert!(p.change(None, NEW).is_err());
        assert_eq!(fs::read_to_string(&out).unwrap(), OLD);
        assert!(!elsewhere.join("config.ts").exists());
    }

    #[test]
    fn the_own_config_can_be_a_link_and_keeps_its_mode() {
        let p = Place::new(&[]);
        let mine = p.dir.path().join("mine/config.ts");
        change_config(&p.config, &global(None, OLD)).unwrap();
        assert_eq!(fs::read_to_string(&mine).unwrap(), OLD);
        assert_eq!(
            change_config(&p.config, &global(None, NEW)),
            Err(CONFIG_CHANGED.into())
        );

        let target = p.dir.path().join("dotfiles.ts");
        fs::rename(&mine, &target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink("../dotfiles.ts", &mine).unwrap();
        change_config(&p.config, &global(Some(OLD), NEW)).unwrap();
        assert!(fs::symlink_metadata(&mine).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&target).unwrap(), NEW);
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);

        fs::remove_file(&target).unwrap();
        let why = change_config(&p.config, &global(None, NEW)).unwrap_err();
        assert_eq!(why, "Your config.ts is a link to a file that is not there.");
        assert!(!p.dir.path().join("code.json").exists());
    }

    #[test]
    fn a_read_only_file_stays() {
        let p = Place::new(&[("config.ts", OLD)]);
        let read_only = fs::Permissions::from_mode(0o444);
        fs::set_permissions(p.path("config.ts"), read_only).unwrap();
        // The root user can write it.
        if File::options()
            .write(true)
            .open(p.path("config.ts"))
            .is_ok()
        {
            return;
        }
        let why = p.change(Some(OLD), NEW).unwrap_err();
        assert_eq!(why, "config.ts is read-only, so nothing was written.");
        assert_eq!(p.text(), OLD);
    }
}

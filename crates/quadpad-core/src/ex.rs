//! The `:` commands quadpad itself answers.
//!
//! The editor runs every ex command that acts on text (`:s`, `:d`,
//! `:sort`, …) on its own and hands the rest to the app as a name and
//! arguments. [`ExCommand::parse`] turns those into the file, tab and
//! quit commands quadpad has; anything it doesn't know is an error the
//! app reports on the command line.

/// One `:` command that acts on files, tabs or the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExCommand {
    /// `:w [file]`: write the active tab, to `path` if one is given.
    Write { path: Option<String>, force: bool },
    /// `:saveas file`: write to `path` and keep editing it there.
    SaveAs { path: String, force: bool },
    /// `:wa`: write every tab that has a file and unsaved edits.
    WriteAll,
    /// `:q`: close the active tab, or quit from the last one.
    Quit { force: bool },
    /// `:wq`, `:x`: write the active tab, then close it.
    WriteQuit,
    /// `:qa`: quit.
    QuitAll,
    /// `:wqa`, `:xa`: write every tab with a file, then quit.
    WriteQuitAll,
    /// `:e file`, `:tabe file`: open a file in a tab.
    Edit(String),
    /// `:tabnew`, `:enew`: a new empty tab.
    New,
    /// `:tabn`, `:bn`: the next tab.
    NextTab,
    /// `:tabp`, `:bp`: the previous tab.
    PrevTab,
    /// `:vs`: show the active tab in a second pane beside this one.
    SplitRight,
}

/// Whether `name` is `full` or an abbreviation of it at least as long as
/// `min`, the way vim's own `:h :write` spells `:w[rite]`.
fn abbreviates(name: &str, min: &str, full: &str) -> bool {
    name.starts_with(min) && full.starts_with(name)
}

impl ExCommand {
    /// The command `name` and `args` spell. `name` carries a trailing
    /// `!` when one was typed. An unknown name, or arguments a known one
    /// can't take, is the message to show.
    pub fn parse(name: &str, args: &[String]) -> Result<ExCommand, String> {
        let (base, force) = match name.strip_suffix('!') {
            Some(base) => (base, true),
            None => (name, false),
        };
        let arg = args.join(" ");
        let arg = (!arg.trim().is_empty()).then(|| arg.trim().to_string());
        let is = |min: &str, full: &str| abbreviates(base, min, full);

        if is("w", "write") {
            return Ok(ExCommand::Write { path: arg, force });
        }
        if is("sav", "saveas") {
            return match arg {
                Some(path) => Ok(ExCommand::SaveAs { path, force }),
                None => Err("E471: Argument required".to_string()),
            };
        }
        if is("e", "edit") || is("tabe", "tabedit") || base == "tabnew" {
            return match arg {
                Some(path) => Ok(ExCommand::Edit(path)),
                None if is("e", "edit") => Err("E471: Argument required".to_string()),
                None => Ok(ExCommand::New),
            };
        }

        let command = if is("q", "quit") || is("clo", "close") || is("tabc", "tabclose") {
            ExCommand::Quit { force }
        } else if base == "wq" || is("x", "xit") || is("exi", "exit") {
            ExCommand::WriteQuit
        } else if is("qa", "qall") || is("quita", "quitall") {
            ExCommand::QuitAll
        } else if is("wqa", "wqall") || is("xa", "xall") {
            ExCommand::WriteQuitAll
        } else if is("wa", "wall") {
            ExCommand::WriteAll
        } else if is("ene", "enew") {
            ExCommand::New
        } else if is("tabn", "tabnext") || is("bn", "bnext") {
            ExCommand::NextTab
        } else if is("tabp", "tabprevious") || is("bp", "bprevious") {
            ExCommand::PrevTab
        } else if is("vs", "vsplit") {
            ExCommand::SplitRight
        } else {
            return Err(match arg {
                Some(arg) => format!("E492: Not an editor command: {name} {arg}"),
                None => format!("E492: Not an editor command: {name}"),
            });
        };
        match arg {
            Some(arg) => Err(format!("E488: Trailing characters: {arg}")),
            None => Ok(command),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<ExCommand, String> {
        let mut words = line.split_whitespace().map(str::to_string);
        let name = words.next().unwrap_or_default();
        ExCommand::parse(&name, &words.collect::<Vec<_>>())
    }

    #[test]
    fn abbreviations_and_full_names_are_the_same_command() {
        for (names, want) in [
            (
                &["w", "wr", "write"][..],
                ExCommand::Write {
                    path: None,
                    force: false,
                },
            ),
            (&["q", "quit", "clo"][..], ExCommand::Quit { force: false }),
            (&["q!", "quit!"][..], ExCommand::Quit { force: true }),
            (&["wq", "x", "xit", "wq!"][..], ExCommand::WriteQuit),
            (&["qa", "qall", "qa!", "quitall"][..], ExCommand::QuitAll),
            (&["wqa", "xa", "xall"][..], ExCommand::WriteQuitAll),
            (&["wa", "wall"][..], ExCommand::WriteAll),
            (&["tabnew", "tabe", "enew"][..], ExCommand::New),
            (&["bn", "tabn", "tabnext"][..], ExCommand::NextTab),
            (&["bp", "tabp"][..], ExCommand::PrevTab),
            (&["vs", "vsplit"][..], ExCommand::SplitRight),
        ] {
            for name in names {
                assert_eq!(parse(name), Ok(want.clone()), ":{name}");
            }
        }
    }

    #[test]
    fn a_file_name_keeps_its_spaces() {
        assert_eq!(
            parse("w! my notes.txt"),
            Ok(ExCommand::Write {
                path: Some("my notes.txt".to_string()),
                force: true
            })
        );
        assert_eq!(parse("e a.txt"), Ok(ExCommand::Edit("a.txt".to_string())));
        assert_eq!(
            parse("tabe a.txt"),
            Ok(ExCommand::Edit("a.txt".to_string()))
        );
    }

    #[test]
    fn mistakes_are_reported_the_way_vim_does() {
        assert_eq!(
            parse("nosuch arg"),
            Err("E492: Not an editor command: nosuch arg".to_string())
        );
        assert_eq!(
            parse("q now"),
            Err("E488: Trailing characters: now".to_string())
        );
        assert_eq!(parse("e"), Err("E471: Argument required".to_string()));
    }
}

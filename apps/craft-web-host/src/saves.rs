//! Where a file an editor hands over is written.
//!
//! In the browser a Craft editor has no file paths: Save of a document without one, Save As and
//! the exports hand the host a file name and its bytes (`Services::download`), as they would to
//! the browser's downloads. The host knows which workspace file each document came from (it
//! keeps that itself, since the engine cannot write a path there) and decides with [`route`].

use crate::{Options, extension, file_name, stem};

/// Where a file the editor handed over goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Save {
    /// The document's own file: its Save (and Save As or an export under the same name) writes
    /// the document back to it, in that file's format.
    InPlace(String),
    /// A document that had no file yet, saved: the new file becomes its file.
    Becomes(String),
    /// Anything else (an export, a copy in another format): written next to the document.
    Copy(String),
}

/// How an app names what it saves.
#[derive(Debug, Clone, Copy)]
pub struct Naming<'a> {
    /// The extension the editor's Save gives a document without a path (`deckcraft`, `xlsx`):
    /// a file under the document's own name with this extension is a save of that document.
    pub native: &'a str,
    /// Extensions of the files a saved document becomes the document of (its own formats).
    pub documents: &'a [&'a str],
}

/// Where the file `name` the editor handed over goes. `file` is the workspace file of the
/// document it came from, `title` the document's title (what the editor names the files it
/// saves, with or without an extension), `last_dir` where the last document was opened or saved.
pub fn route(
    opts: &Options,
    naming: &Naming,
    name: &str,
    file: Option<&str>,
    title: &str,
    last_dir: Option<&str>,
) -> Save {
    let name = file_name(name);
    let ext = extension(name);
    match file {
        Some(f) => {
            if name == file_name(f) || (ext == naming.native && stem(name) == stem(f)) {
                Save::InPlace(f.to_owned())
            } else {
                Save::Copy(opts.save_path(Some(f), name))
            }
        }
        None => {
            let dir = last_dir.unwrap_or(&opts.root);
            let path = format!("{}/{name}", dir.trim_end_matches('/'));
            let own = stem(name) == title || stem(name) == stem(title);
            if own && naming.documents.contains(&ext.as_str()) {
                Save::Becomes(path)
            } else {
                Save::Copy(path)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> Options {
        Options::parse(
            &json!({"api": "http://127.0.0.1:1", "token": "t", "app": "a", "root": "/w"}),
        )
        .unwrap_or_else(|e| unreachable!("{e}"))
    }

    const DECK: Naming = Naming {
        native: "deckcraft",
        documents: &["pptx", "potx", "ppsx", "deckcraft"],
    };
    const GRID: Naming = Naming {
        native: "xlsx",
        documents: &["xlsx", "xlsm", "xltx", "xltm"],
    };

    #[test]
    fn saves_go_back_to_the_documents_file() {
        let o = opts();
        let deck = Some("/w/sub/Deck.pptx");
        // DeckCraft's Ctrl+S on a presentation opened from Deck.pptx: "Deck.deckcraft".
        assert_eq!(
            route(&o, &DECK, "Deck.deckcraft", deck, "Deck", None),
            Save::InPlace("/w/sub/Deck.pptx".into())
        );
        assert_eq!(
            route(&o, &DECK, "Deck.pptx", deck, "Deck", None),
            Save::InPlace("/w/sub/Deck.pptx".into())
        );
        // GridCraft's Save of sales.xlsm hands over "sales.xlsx".
        assert_eq!(
            route(
                &o,
                &GRID,
                "sales.xlsx",
                Some("/w/sales.xlsm"),
                "sales.xlsm",
                None
            ),
            Save::InPlace("/w/sales.xlsm".into())
        );
    }

    #[test]
    fn exports_and_copies_go_next_to_it() {
        let o = opts();
        let deck = Some("/w/sub/Deck.pptx");
        assert_eq!(
            route(&o, &DECK, "Deck.pdf", deck, "Deck", None),
            Save::Copy("/w/sub/Deck.pdf".into())
        );
        assert_eq!(
            route(&o, &DECK, "Other.deckcraft", deck, "Deck", None),
            Save::Copy("/w/sub/Other.deckcraft".into())
        );
        assert_eq!(
            route(&o, &DECK, "../../etc/x.png", deck, "Deck", None),
            Save::Copy("/w/sub/x.png".into())
        );
    }

    #[test]
    fn a_new_documents_first_save_becomes_its_file() {
        let o = opts();
        assert_eq!(
            route(
                &o,
                &DECK,
                "Presentation1.deckcraft",
                None,
                "Presentation1",
                None
            ),
            Save::Becomes("/w/Presentation1.deckcraft".into())
        );
        assert_eq!(
            route(
                &o,
                &DECK,
                "Presentation1.pptx",
                None,
                "Presentation1",
                Some("/w/sub")
            ),
            Save::Becomes("/w/sub/Presentation1.pptx".into())
        );
        assert_eq!(
            route(&o, &GRID, "Book1.xlsx", None, "Book1", None),
            Save::Becomes("/w/Book1.xlsx".into())
        );
        // An imported workbook (no file of its own): its Save becomes a new .xlsx.
        assert_eq!(
            route(&o, &GRID, "data.xlsx", None, "data.csv", None),
            Save::Becomes("/w/data.xlsx".into())
        );
        assert_eq!(
            route(&o, &DECK, "Presentation1.pdf", None, "Presentation1", None),
            Save::Copy("/w/Presentation1.pdf".into())
        );
    }
}

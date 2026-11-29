//! Account symbol ("pictogram") - **placeholder**.
//!
//! The emulator calls this the account symbol: four letters, sent by the server as row 0 of the login reply (the
//! client accepts 4 or 5 characters, the 5th being a tolerated `\r`). This module is the boundary where a future
//! server hookup will go. Today the value is only validated and kept in the app's own settings file.

/// Result of validating a symbol. Invalid symbols are warned about, never blocked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolCheck {
    Empty,
    Ok,
    Warning(String),
}

pub fn check(s: &str) -> SymbolCheck {
    let s = s.trim();
    if s.is_empty() {
        SymbolCheck::Empty
    } else if s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic()) {
        SymbolCheck::Ok
    } else {
        SymbolCheck::Warning(format!("'{s}' is not 4 ASCII letters; the client expects a 4-letter symbol"))
    }
}

/// Send the symbol to the server.
///
/// **The server hookup does not exist yet**: nothing is sent anywhere. The emulator assigns symbols itself (a
/// random 4-letter one at first login) and there is no endpoint for a client to choose one. When the server grows
/// one, implement it here; the GUI already calls this function.
pub fn set_symbol(symbol: &str) -> Result<(), String> {
    let _ = check(symbol);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks() {
        assert_eq!(check("WxYz"), SymbolCheck::Ok);
        assert_eq!(check(""), SymbolCheck::Empty);
        assert!(matches!(check("abc"), SymbolCheck::Warning(_)));
        assert!(matches!(check("ab1d"), SymbolCheck::Warning(_)));
        assert!(matches!(check("äbcd"), SymbolCheck::Warning(_)));
        assert!(set_symbol("abcd").is_ok());
    }
}

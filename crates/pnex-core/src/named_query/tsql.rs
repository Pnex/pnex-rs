//! Whether a T-SQL text only reads (connectors.md D1631).
//!
//! SQL Server has no read-only session, and a `COMMIT` inside the text leaves a
//! transaction that would be rolled back. Every statement that writes, or that
//! changes the session, starts with a reserved word: such a word cannot be a bare
//! name, so finding one outside quotes is enough to refuse the text. A full parser is
//! not: it may read `select 1 commit` as an alias, where the server commits.

/// Reserved words a read never needs, plus the functions that send a text to another
/// server, where nothing checks it.
const REFUSED: &[&str] = &[
    "ADD",
    "ALTER",
    "BACKUP",
    "BEGIN",
    "BULK",
    "CHECKPOINT",
    "CLOSE",
    "COMMIT",
    "CREATE",
    "DBCC",
    "DEALLOCATE",
    "DECLARE",
    "DELETE",
    "DENY",
    "DISABLE",
    "DROP",
    "DUMP",
    "ENABLE",
    "EXEC",
    "EXECUTE",
    "GOTO",
    "GRANT",
    "IF",
    "INSERT",
    "INTO",
    "KILL",
    "LOAD",
    "MERGE",
    "OPEN",
    "OPENDATASOURCE",
    "OPENQUERY",
    "OPENROWSET",
    "PRINT",
    "RAISERROR",
    "RECONFIGURE",
    "RESTORE",
    "RETURN",
    "REVERT",
    "REVOKE",
    "ROLLBACK",
    "SAVE",
    "SET",
    "SHUTDOWN",
    "TRAN",
    "TRANSACTION",
    "TRUNCATE",
    "UPDATE",
    "UPDATETEXT",
    "USE",
    "WAITFOR",
    "WHILE",
    "WRITETEXT",
];

/// The bare words of a text, in capitals: no string, quoted name or comment. `None`
/// when one of them is not closed.
fn words(sql: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' | '[' => {
                let end = if c == '[' { ']' } else { c };
                loop {
                    // A doubled end is the character itself.
                    if chars.next()? == end && chars.next_if_eq(&end).is_none() {
                        break;
                    }
                }
            }
            '-' if chars.next_if_eq(&'-').is_some() => loop {
                match chars.next() {
                    // A lone carriage return ends the comment too.
                    None | Some('\n' | '\r') => break,
                    // Another line end: what the server makes of it is not sure.
                    Some('\0' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}') => {
                        return None
                    }
                    Some(_) => {}
                }
            },
            '/' if chars.next_if_eq(&'*').is_some() => {
                let mut depth = 1;
                while depth > 0 {
                    match chars.next()? {
                        '*' if chars.next_if_eq(&'/').is_some() => depth -= 1,
                        '/' if chars.next_if_eq(&'*').is_some() => depth += 1,
                        _ => {}
                    }
                }
            }
            // `@x`, `#x` and `1x` too: none of them is a reserved word.
            c if c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '$') => {
                let mut word = String::from(c);
                while let Some(c) =
                    chars.next_if(|c| c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '$'))
                {
                    word.push(c);
                }
                // `1e5delete` is a number then a word for the server.
                if c.is_ascii_digit()
                    && word
                        .chars()
                        .any(|c| !c.is_ascii_hexdigit() && c != 'x' && c != 'X')
                {
                    return None;
                }
                out.push(word.to_uppercase());
            }
            _ => {}
        }
    }
    Some(out)
}

/// A `SELECT`, with its `WITH` if any, and nothing that writes.
pub fn reads_only(sql: &str) -> bool {
    let Some(words) = words(sql) else {
        return false;
    };
    matches!(words.first().map(String::as_str), Some("SELECT" | "WITH"))
        && !words.iter().any(|w| REFUSED.contains(&w.as_str()))
        // It moves a sequence, and no rollback brings it back.
        && !words.windows(3).any(|w| w == ["NEXT", "VALUE", "FOR"])
}

/// A write that would end the transaction PNeX opened, so a test could not undo it.
pub fn ends_transaction(sql: &str) -> bool {
    words(sql).is_none_or(|words| {
        words
            .iter()
            .any(|w| matches!(w.as_str(), "COMMIT" | "ROLLBACK" | "TRAN" | "TRANSACTION"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pass() {
        for sql in [
            "select top 10 * from dbo.a with (nolock) order by id",
            "SELECT TOP (@P1) [id], v AS [delete] FROM [dbo].[a]]b] WHERE v = N'it''s; drop'",
            "with c as (select * from a) select * from c option (recompile)",
            "select \"update\" from a -- delete\n where n = 0x0F and m = 1e5",
            "select * from a /* /* drop */ exec */ for json path",
            "select * from openjson('[1]') with (v int '$')",
            "select updated_at, set_id from a order by id offset 5 rows fetch next 5 rows only;",
        ] {
            assert!(reads_only(sql), "{sql}");
        }
    }

    #[test]
    fn a_write_keeps_the_transaction_open() {
        assert!(!ends_transaction(
            "update a set v = 'commit' where id = @P1"
        ));
        assert!(ends_transaction("delete from a commit"));
        assert!(ends_transaction("delete from a; begin tran"));
    }

    #[test]
    fn writes_and_session_changes_are_refused() {
        for sql in [
            "",
            "delete from a",
            "sp_who",
            "select 1; delete from a",
            "select 1 commit",
            "select 1 commit delete from a",
            "select 1 CoMmIt",
            "select * into b from a",
            "with c as (select * from a) delete from c",
            "select * from a exec('x')",
            "select 1 -- x\ndelete from a",
            "select 1 -- x\rdelete from a\n",
            "select 1 -- x\u{2028}' \ndelete from a -- '",
            "select '/*' delete from a select '*/'",
            "select [a'] delete from a select [']",
            "select 1delete from a",
            "select 1e5delete from a",
            "select next value for s",
            "select * from openquery(far, 'delete from a')",
            "select 'open",
            "select 1 /* open",
        ] {
            assert!(!reads_only(sql), "{sql}");
        }
    }
}

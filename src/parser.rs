//! Parser for the CSV that PresentMon 2.6.1 streams to stdout.
//!
//! Columns are found by header name, never by fixed position, so different
//! PresentMon options (which add or remove columns) keep working.

/// One presented frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame<'a> {
    pub app: &'a str,
    pub pid: u32,
    pub swap_chain: u64,
    /// PresentMon's `MsBetweenPresents`: time since this swap chain's previous
    /// Present() call. It is 0 for the first frame seen.
    pub ms_between_presents: f64,
}

#[derive(Debug, PartialEq)]
pub enum Line<'a> {
    Header,
    Frame(Frame<'a>),
    Blank,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The header lacks a column we need (wrong PresentMon version or flags).
    MissingColumn(&'static str),
    /// A data row could not be read. Skipping it is safe.
    BadRow(&'static str),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingColumn(c) => write!(f, "PresentMon's output has no \"{c}\" column"),
            Self::BadRow(why) => write!(f, "unreadable PresentMon row: {why}"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Columns {
    count: usize,
    pid: usize,
    swap_chain: usize,
    ms: usize,
}

#[derive(Debug, Default)]
pub struct Parser {
    columns: Option<Columns>,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn parse<'a>(&mut self, line: &'a str) -> Result<Line<'a>, ParseError> {
        let line = line
            .trim_start_matches('\u{feff}')
            .trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return Ok(Line::Blank);
        }
        match self.columns {
            Some(columns) => parse_row(line, columns).map(Line::Frame),
            None => {
                self.columns = Some(parse_header(line)?);
                Ok(Line::Header)
            }
        }
    }
}

fn parse_header(line: &str) -> Result<Columns, ParseError> {
    let find = |name: &'static str| {
        line.split(',')
            .position(|c| c == name)
            .ok_or(ParseError::MissingColumn(name))
    };
    if find("Application")? != 0 {
        return Err(ParseError::MissingColumn("Application"));
    }
    Ok(Columns {
        count: line.split(',').count(),
        pid: find("ProcessID")?,
        swap_chain: find("SwapChainAddress")?,
        ms: find("MsBetweenPresents")?,
    })
}

fn parse_row(line: &str, columns: Columns) -> Result<Frame<'_>, ParseError> {
    // PresentMon does not quote names, and a Windows file name may contain
    // commas. Any surplus commas therefore belong to the first column.
    let found = line.split(',').count();
    let extra = found
        .checked_sub(columns.count)
        .ok_or(ParseError::BadRow("too few columns"))?;

    let mut app_end = 0;
    for (n, (at, _)) in line.match_indices(',').enumerate() {
        if n == extra {
            app_end = at;
            break;
        }
    }

    let (mut pid, mut chain, mut ms) = (None, None, None);
    for (i, field) in line[app_end + 1..].split(',').enumerate() {
        let i = i + 1;
        if i == columns.pid {
            pid = field.parse().ok();
        } else if i == columns.swap_chain {
            chain = field
                .strip_prefix("0x")
                .and_then(|h| u64::from_str_radix(h, 16).ok());
        } else if i == columns.ms {
            ms = field
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0);
        }
    }

    Ok(Frame {
        app: &line[..app_end],
        pid: pid.ok_or(ParseError::BadRow("bad ProcessID"))?,
        swap_chain: chain.ok_or(ParseError::BadRow("bad SwapChainAddress"))?,
        ms_between_presents: ms.ok_or(ParseError::BadRow("bad MsBetweenPresents"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,TimeInSeconds,MsBetweenSimulationStart,MsBetweenPresents,MsInPresentAPI";

    fn ready() -> Parser {
        let mut p = Parser::new();
        assert_eq!(p.parse(HEADER), Ok(Line::Header));
        p
    }

    #[test]
    fn reads_a_row() {
        let row = "game.exe,4242,0x1F00AB,DXGI,0,512,1.5,NA,8.3333,0.1\r\n";
        let expected = Frame {
            app: "game.exe",
            pid: 4242,
            swap_chain: 0x1F00AB,
            ms_between_presents: 8.3333,
        };
        assert_eq!(ready().parse(row), Ok(Line::Frame(expected)));
    }

    #[test]
    fn finds_columns_by_name_when_the_order_changes() {
        let mut p = Parser::new();
        p.parse("Application,MsBetweenPresents,SwapChainAddress,Extra,ProcessID")
            .unwrap();
        let Ok(Line::Frame(f)) = p.parse("g.exe,16.6,0x1,zzz,7") else {
            panic!()
        };
        assert_eq!((f.pid, f.swap_chain, f.ms_between_presents), (7, 1, 16.6));
    }

    #[test]
    fn keeps_commas_that_belong_to_the_program_name() {
        let Ok(Line::Frame(f)) = ready().parse("Me, Myself, I.exe,9,0x2,DXGI,1,0,1.0,NA,5.0,0.1")
        else {
            panic!()
        };
        assert_eq!((f.app, f.pid), ("Me, Myself, I.exe", 9));
    }

    #[test]
    fn accepts_a_byte_order_mark_and_blank_lines() {
        let mut p = Parser::new();
        assert_eq!(p.parse("\r\n"), Ok(Line::Blank));
        assert_eq!(p.parse(&format!("\u{feff}{HEADER}\r\n")), Ok(Line::Header));
    }

    #[test]
    fn a_missing_column_is_reported_by_name() {
        let result = Parser::new().parse("Application,ProcessID,SwapChainAddress,FrameTime");
        assert_eq!(result, Err(ParseError::MissingColumn("MsBetweenPresents")));
    }

    #[test]
    fn bad_rows_are_errors_and_do_not_stop_later_rows() {
        let mut p = ready();
        for bad in [
            "game.exe,42",
            "game.exe,x,0x1,DXGI,0,0,1.0,NA,8.0,0.1",
            "game.exe,42,zz,DXGI,0,0,1.0,NA,8.0,0.1",
            "game.exe,42,0x1,DXGI,0,0,1.0,NA,NA,0.1",
            "game.exe,42,0x1,DXGI,0,0,1.0,NA,-3.0,0.1",
            "game.exe,42,0x1,DXGI,0,0,1.0,NA,inf,0.1",
        ] {
            assert!(matches!(p.parse(bad), Err(ParseError::BadRow(_))), "{bad}");
        }
        assert!(matches!(
            p.parse("game.exe,42,0x1,DXGI,0,0,1.0,NA,8.0,0.1"),
            Ok(Line::Frame(_))
        ));
    }
}

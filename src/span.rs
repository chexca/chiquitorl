/// Ubicación exacta en el código fuente (offsets en bytes y línea/columna 1-based).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(start: usize, end: usize, line: usize, col: usize) -> Self {
        Self {
            start,
            end,
            line,
            col,
        }
    }

    pub fn merge(self, other: Span) -> Span {
        let (start, line, col) = if self.start <= other.start {
            (self.start, self.line, self.col)
        } else {
            (other.start, other.line, other.col)
        };
        let end = self.end.max(other.end);
        Span {
            start,
            end,
            line,
            col,
        }
    }
}

/// Representa un archivo fuente `.cqt` cargado en memoria.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub name: String,
    pub source: String,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
        }
    }

    /// Devuelve el contenido de la línea 1-based (sin salto de línea final).
    pub fn line_text(&self, line_1based: usize) -> &str {
        if line_1based == 0 {
            return "";
        }
        self.source
            .lines()
            .nth(line_1based - 1)
            .unwrap_or("")
    }
}

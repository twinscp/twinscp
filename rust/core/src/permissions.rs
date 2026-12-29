//! The twelve permission bits used by chmod, without the file type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode(u16);

impl Mode {
    #[must_use]
    pub fn new(bits: u16) -> Option<Self> {
        (bits <= 0o7777).then_some(Self(bits))
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        if !(3..=4).contains(&text.len()) || !text.bytes().all(|b| matches!(b, b'0'..=b'7')) {
            return None;
        }
        u16::from_str_radix(text, 8).ok().map(Self)
    }

    #[must_use]
    pub fn bits(self) -> u16 {
        self.0
    }

    #[must_use]
    pub fn octal(self) -> String {
        format!("{:04o}", self.0)
    }

    /// The nine checkboxes only change rwx bits. Keep setuid, setgid and sticky.
    #[must_use]
    pub fn with_rwx(self, rwx: u16) -> Self {
        Self((self.0 & 0o7000) | (rwx & 0o777))
    }

    #[must_use]
    pub fn symbolic(self) -> String {
        let mut result = String::with_capacity(9);
        for (shift, flag, special) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
            let group = self.0 >> shift;
            result.push(if group & 4 == 0 { '-' } else { 'r' });
            result.push(if group & 2 == 0 { '-' } else { 'w' });
            result.push(match (self.0 & flag != 0, group & 1 != 0) {
                (true, true) => special,
                (true, false) => special.to_ascii_uppercase(),
                (false, true) => 'x',
                (false, false) => '-',
            });
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::Mode;

    #[test]
    fn rejects_incomplete_and_out_of_range_modes() {
        for input in ["", "0", "00", "888", "00000", "+77", "-01", " 644", "7é"] {
            assert_eq!(Mode::parse(input), None);
        }
        assert_eq!(Mode::new(0o10000), None);
        assert_eq!(Mode::parse("000").unwrap().bits(), 0);
    }

    #[test]
    fn special_bits_survive_edits() {
        let mode = Mode::parse("7644").unwrap();
        assert_eq!(mode.symbolic(), "rwSr-Sr-T");
        let edited = mode.with_rwx(0o755);
        assert_eq!(edited.octal(), "7755");
        assert_eq!(edited.symbolic(), "rwsr-sr-t");
        assert_eq!(Mode::parse("644").unwrap().octal(), "0644");
    }

    #[test]
    fn all_modes_round_trip() {
        for bits in 0..=0o7777 {
            let mode = Mode::new(bits).unwrap();
            assert_eq!(Mode::parse(&mode.octal()), Some(mode));
            assert_eq!(mode.symbolic().len(), 9);
        }
    }
}

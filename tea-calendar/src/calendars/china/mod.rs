mod ib;
mod others;
mod sse;

use chrono::NaiveDate;
pub use ib::IB;
pub use others::{CFFEX, SZE};
pub use sse::SSE;

use crate::Calendar;

#[derive(Debug, Clone, Copy, Default)]
pub struct China<M>(M);

impl<M: Calendar> Calendar for China<M> {
    #[inline]
    fn is_business_day(&self, date: NaiveDate) -> bool {
        self.0.is_business_day(date)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Calendar, date};

    #[test]
    fn test_sse() {
        assert_eq!(SSE.is_business_day(date!(2025, 5, 21)), true); // working day
        assert_eq!(SSE.is_business_day(date!(2025, 5, 2)), false); // holiday
        assert_eq!(SSE.is_business_day(date!(2025, 5, 17)), false); // weekend
        assert_eq!(SSE.is_business_day(date!(2025, 4, 27)), false); // working weekend
    }

    #[test]
    fn test_ib() {
        assert_eq!(IB.is_business_day(date!(2025, 5, 21)), true); // working day
        assert_eq!(IB.is_business_day(date!(2025, 5, 2)), false); // holiday
        assert_eq!(IB.is_business_day(date!(2025, 5, 17)), false); // weekend
        assert_eq!(IB.is_business_day(date!(2025, 4, 27)), true); // working weekend
    }

    #[test]
    fn test_2027() {
        // 国办发明电〔2026〕10号
        let holidays = [
            date!(2027, 1, 1),
            date!(2027, 2, 5),
            date!(2027, 2, 8),
            date!(2027, 2, 9),
            date!(2027, 2, 10),
            date!(2027, 2, 11),
            date!(2027, 2, 12),
            date!(2027, 4, 5),
            date!(2027, 5, 3),
            date!(2027, 5, 4),
            date!(2027, 5, 5),
            date!(2027, 6, 9),
            date!(2027, 9, 15),
            date!(2027, 10, 1),
            date!(2027, 10, 4),
            date!(2027, 10, 5),
            date!(2027, 10, 6),
            date!(2027, 10, 7),
        ];
        for d in holidays {
            assert!(!SSE.is_business_day(d), "{d}");
            assert!(!IB.is_business_day(d), "{d}");
        }
        let working_weekends = [
            date!(2027, 1, 31),
            date!(2027, 2, 14),
            date!(2027, 5, 8),
            date!(2027, 9, 26),
            date!(2027, 10, 9),
        ];
        for d in working_weekends {
            assert!(!SSE.is_business_day(d), "{d}");
            assert!(IB.is_business_day(d), "{d}");
        }
        // first trading days after each holiday
        for d in [
            date!(2027, 1, 4),
            date!(2027, 2, 15),
            date!(2027, 4, 6),
            date!(2027, 5, 6),
            date!(2027, 6, 10),
            date!(2027, 9, 16),
            date!(2027, 10, 8),
        ] {
            assert!(SSE.is_business_day(d), "{d}");
        }
    }
}

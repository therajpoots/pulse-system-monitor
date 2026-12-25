//! Where in the world an address is, as far as that can be known without asking anybody: from the lists
//! that the registries of the internet, the network operators and the cloud providers publish (December
//! 2026, see assets/make_map.py), and from the airport codes that some operators put into the names of
//! their servers. Packed in the program and unfolded while a map is shown.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError, Weak};

static PACKED: &[u8] = include_bytes!("../assets/places.bin");

/// Reads the packed files.
pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data, at: 0 }
    }

    fn byte(&mut self) -> u8 {
        let byte = self.data.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        byte
    }

    /// Seven bits at a time, the smallest first; the highest bit says that more follows.
    pub fn number(&mut self) -> u64 {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let byte = self.byte();
            value |= u64::from(byte & 0x7F) << shift;
            shift += 7;
            if byte & 0x80 == 0 || shift > 56 {
                return value;
            }
        }
    }

    pub fn signed(&mut self) -> i64 {
        let value = self.number() as i64;
        if value & 1 == 0 { value >> 1 } else { -(value >> 1) - 1 }
    }

    pub fn small(&mut self) -> u8 {
        self.byte()
    }

    /// Hundredths of a degree.
    pub fn degrees(&mut self) -> f32 {
        i16::from_le_bytes([self.byte(), self.byte()]) as f32 / 100.0
    }

    fn letters<const N: usize>(&mut self) -> [u8; N] {
        std::array::from_fn(|_| self.byte())
    }

    fn words(&mut self) -> Box<str> {
        let length = self.number() as usize;
        let end = (self.at + length).min(self.data.len());
        let words = String::from_utf8_lossy(&self.data[self.at.min(end)..end]).into();
        self.at = end;
        words
    }
}

pub fn unpack(packed: &[u8]) -> Vec<u8> {
    miniz_oxide::inflate::decompress_to_vec_zlib(packed).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Place {
    /// The same address answers from many places: the nearest one takes the call.
    Everywhere,
    City(u16),
    /// Only the country is known.
    Country(u16),
}

/// How the place of a server is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The airport code in its name.
    Name,
    /// The list of the network operator or the cloud.
    Operator,
    /// The country its address was given to.
    Registry,
    /// The same address answers from many places.
    Everywhere,
    /// The lists name a place that is too far away for the time the answer took.
    TooQuick,
}

impl How {
    pub fn words(self) -> &'static str {
        match self {
            How::Name => "The name of the server tells its city.",
            How::Operator => "Its network operator says where this address is used.",
            How::Registry => "Only the country is known: the one the address was given to. The line ends in its middle.",
            How::Everywhere => "The same address answers in many cities, and the nearest one takes the call.",
            How::TooQuick => "It answers too quickly to be where the lists say, so a server near you takes the call.",
        }
    }
}

struct Country {
    code: [u8; 2],
    name: Box<str>,
    lat: f32,
    lon: f32,
}

struct City {
    name: Box<str>,
    country: u8,
    lat: f32,
    lon: f32,
}

pub struct Book {
    countries: Vec<Country>,
    /// The largest first.
    cities: Vec<City>,
    /// Airport codes in order, with their city.
    codes: Vec<([u8; 3], u16)>,
    /// First block of 256 addresses and the place from there on.
    v4: Vec<(u32, u16)>,
    /// The same for the first 48 bits of the long addresses.
    v6: Vec<(u64, u16)>,
}

/// Unfolded while somebody holds it, and gone afterwards.
pub fn book() -> Arc<Book> {
    static OPEN: Mutex<Weak<Book>> = Mutex::new(Weak::new());
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.upgrade().unwrap_or_else(|| {
        let book = Arc::new(Book::read(&unpack(PACKED)));
        *open = Arc::downgrade(&book);
        book
    })
}

impl Book {
    fn read(data: &[u8]) -> Book {
        let mut from = Reader::new(data);
        let countries = (0..from.number()).map(|_| Country { code: from.letters(), lat: from.degrees(), lon: from.degrees(), name: from.words() }).collect();
        let cities = (0..from.number()).map(|_| City { country: from.byte(), lat: from.degrees(), lon: from.degrees(), name: from.words() }).collect();
        let codes = (0..from.number()).map(|_| (from.letters(), u16::from_le_bytes([from.byte(), from.byte()]))).collect();
        let places: Vec<u16> = (0..from.number()).map(|_| from.number() as u16).collect();
        let row = |from: &mut Reader| -> Vec<(u64, u16)> {
            let count = from.number() as usize;
            let mut at = 0;
            let firsts: Vec<u64> = (0..count)
                .map(|_| {
                    at += from.number();
                    at
                })
                .collect();
            firsts.into_iter().map(|first| (first, places.get(from.number() as usize).copied().unwrap_or(0))).collect()
        };
        let v4 = row(&mut from).into_iter().map(|(first, place)| (first as u32, place)).collect();
        let v6 = row(&mut from);
        Book { countries, cities, codes, v4, v6 }
    }

    fn place(&self, number: u16) -> Place {
        match number as usize {
            0 => Place::Everywhere,
            n if n <= self.cities.len() => Place::City(number - 1),
            n => Place::Country((n - 1 - self.cities.len()).min(self.countries.len() - 1) as u16),
        }
    }

    /// Where the lists say an address is; nothing for the ones that are not on the internet.
    pub fn by_address(&self, ip: &IpAddr) -> Option<Place> {
        fn find<T: Copy + Ord>(row: &[(T, u16)], block: T) -> Option<u16> {
            row[..row.partition_point(|(first, _)| *first <= block)].last().map(|(_, place)| *place)
        }
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(*ip, IpAddr::V4),
            IpAddr::V4(_) => *ip,
        };
        if crate::sources::net::is_local(&ip) || ip.is_multicast() {
            return None;
        }
        let number = match ip {
            IpAddr::V4(v4) => find(&self.v4, u32::from(v4) >> 8),
            IpAddr::V6(v6) => find(&self.v6, (u128::from(v6) >> 80) as u64),
        };
        number.map(|number| self.place(number))
    }

    /// Where the name of a server says it stands.
    pub fn by_name(&self, host: &str) -> Option<Place> {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        codes_in(&host).into_iter().find_map(|code| {
            let at = self.codes.binary_search_by_key(&code, |(known, _)| *known).ok()?;
            Some(Place::City(self.codes[at].1))
        })
    }

    /// Where a server stands, by its name, else by its address, and how that is known. The large networks
    /// answer from many places with the same address; what the registry says about them is only the
    /// home of the company.
    pub fn locate(&self, ip: &IpAddr, host: Option<&str>) -> Option<(Place, How)> {
        const EVERYWHERE: [&str; 13] = [
            "Akamai", "Amazon CloudFront", "Apple", "Bunny CDN", "CDN77 (CDN, VPN)", "Cisco OpenDNS", "Cloudflare", "Fastly", "Google", "Meta", "Microsoft", "Netflix",
            "Quad9",
        ];
        let listed = self.by_address(ip)?;
        if let Some(place) = host.and_then(|host| self.by_name(host)) {
            return Some((place, How::Name));
        }
        Some(match listed {
            Place::Country(_) if crate::owners::of(ip).is_some_and(|owner| EVERYWHERE.contains(&owner)) => (Place::Everywhere, How::Everywhere),
            Place::Country(_) => (listed, How::Registry),
            Place::City(_) => (listed, How::Operator),
            Place::Everywhere => (listed, How::Everywhere),
        })
    }

    /// "Frankfurt, Germany".
    pub fn name(&self, place: Place) -> String {
        match place {
            Place::Everywhere => "near you".to_owned(),
            Place::City(n) => {
                let city = &self.cities[n as usize];
                let country = &self.countries[city.country as usize].name;
                // Singapore, Singapore
                if *city.name == **country { country.to_string() } else { format!("{}, {country}", city.name) }
            }
            Place::Country(n) => self.countries[n as usize].name.to_string(),
        }
    }

    /// The name of the city or the country alone.
    pub fn short_name(&self, place: Place) -> &str {
        match place {
            Place::Everywhere => "near you",
            Place::City(n) => &self.cities[n as usize].name,
            Place::Country(n) => &self.countries[n as usize].name,
        }
    }

    pub fn country(&self, place: Place) -> Option<&str> {
        match place {
            Place::Everywhere => None,
            Place::City(n) => Some(&self.countries[self.cities[n as usize].country as usize].name),
            Place::Country(n) => Some(&self.countries[n as usize].name),
        }
    }

    /// Latitude and longitude; of a country its middle.
    pub fn position(&self, place: Place) -> Option<(f32, f32)> {
        match place {
            Place::Everywhere => None,
            Place::City(n) => self.cities.get(n as usize).map(|city| (city.lat, city.lon)),
            Place::Country(n) => self.countries.get(n as usize).map(|country| (country.lat, country.lon)),
        }
    }

    /// Where this PC probably stands: `words` names cities of its time zone ("Islamabad, Karachi"),
    /// `country` is the two letters of its region.
    pub fn home(&self, words: &str, country: &str) -> Option<Place> {
        let words = words.to_lowercase();
        let named = |city: &City| !city.name.is_empty() && words.split([',', ';', '/', '(', ')']).any(|word| word.trim().replace('_', " ") == city.name.to_lowercase());
        let here = |city: &City| self.countries[city.country as usize].code.eq_ignore_ascii_case(country.as_bytes().get(..2).unwrap_or(b"--"));
        let find = |fits: &dyn Fn(&City) -> bool| self.cities.iter().position(fits).map(|n| Place::City(n as u16));
        find(&|city| named(city) && here(city)).or_else(|| find(&|city| here(city))).or_else(|| find(&|city| named(city)))
    }

    /// The city next to a point.
    pub fn nearest(&self, lat: f32, lon: f32) -> Option<Place> {
        let far = |city: &City| kilometres((lat, lon), (city.lat, city.lon));
        (0..self.cities.len()).min_by(|a, b| far(&self.cities[*a]).total_cmp(&far(&self.cities[*b]))).map(|n| Place::City(n as u16))
    }
}

/// Along the surface of the earth.
pub fn kilometres(a: (f32, f32), b: (f32, f32)) -> f32 {
    let (lat1, lon1, lat2, lon2) = (a.0.to_radians(), a.1.to_radians(), b.0.to_radians(), b.1.to_radians());
    let h = ((lat2 - lat1) / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * ((lon2 - lon1) / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

/// The airport codes that may stand in the name of a server, by the habits of its operator.
fn codes_in(host: &str) -> Vec<[u8; 3]> {
    let labels: Vec<&str> = host.split('.').collect();
    let first = labels[0];
    // "fra24" and "fra24s05" begin with a code, "in-f14" does not
    let leading = |word: &str| -> Option<[u8; 3]> {
        let bytes = word.as_bytes();
        let code: [u8; 3] = bytes.get(..3)?.try_into().ok()?;
        (code.iter().all(u8::is_ascii_lowercase) && bytes.get(3).is_some_and(u8::is_ascii_digit)).then_some(code)
    };
    let found: Vec<Option<[u8; 3]>> = if host.ends_with(".1e100.net") {
        // "fra24s05-in-f14", and since 2024 "pnfraa-ac-in-f3"
        let word = first.split('-').next().unwrap_or("");
        let inner = (word.len() >= 6 && word.bytes().all(|b| b.is_ascii_lowercase())).then(|| word.as_bytes()[2..5].try_into().ok()).flatten();
        vec![leading(word), inner]
    } else if host.ends_with(".cloudfront.net") {
        labels.iter().skip(1).map(|label| leading(label)).collect()
    } else if [".fbcdn.net", ".facebook.com", ".whatsapp.net", ".instagram.com", ".cdninstagram.com"].iter().any(|end| host.ends_with(end)) {
        // "edge-star-mini-shv-01-fra3"
        vec![first.rsplit('-').next().and_then(leading)]
    } else if host.ends_with(".nflxvideo.net") || host.ends_with(".nflxext.com") {
        first.split('-').map(leading).collect()
    } else if host.ends_with(".aaplimg.com") || host.ends_with(".applimg.com") {
        // the country, then the city: "defra1-vip-bx-003"
        vec![first.split('-').next().and_then(|word| word.get(2..)).and_then(leading)]
    } else if [".ttvnw.net", ".justin.tv", ".fastly.net", ".steamcontent.com", ".valve.net", ".gcore.lu", ".cdn77.com", ".edgecastcdn.net"].iter().any(|end| host.ends_with(end)) {
        host.split(['.', '-']).map(leading).collect()
    } else {
        Vec::new()
    };
    found.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(book: &Book, address: &str) -> String {
        book.locate(&address.parse().unwrap(), None).map_or("nowhere".to_owned(), |(place, _)| book.name(place))
    }

    #[test]
    fn known_servers_are_where_they_should_be() {
        let book = book();
        assert_eq!(at(&book, "1.1.1.1"), "near you");
        assert_eq!(at(&book, "2606:4700:4700::1111"), "near you");
        // the clouds publish their regions, the others their country or city
        assert_eq!(at(&book, "3.120.0.1"), "Frankfurt, Germany");
        assert_eq!(at(&book, "18.184.0.1"), "Frankfurt, Germany");
        assert_eq!(at(&book, "13.76.0.1"), "Singapore");
        assert!(at(&book, "193.0.6.139").ends_with("Netherlands"), "{}", at(&book, "193.0.6.139"));
        assert!(at(&book, "103.255.4.1").ends_with("Pakistan"), "{}", at(&book, "103.255.4.1"));
        assert!(at(&book, "2001:67c:2e8:22::c100:68b").ends_with("Netherlands"));
        assert_eq!(at(&book, "8.8.8.8"), "near you");
        assert_eq!(at(&book, "192.168.0.1"), "nowhere");
        let named = book.locate(&"142.250.185.78".parse().unwrap(), Some("fra24s05-in-f14.1e100.net"));
        assert!(matches!(named, Some((Place::City(_), How::Name))));
        assert_eq!(at(&book, "fe80::1"), "nowhere");
    }

    #[test]
    fn names_of_servers_tell_their_city() {
        let book = book();
        let city = |host: &str| book.by_name(host).map(|place| book.short_name(place).to_owned()).unwrap_or_default();
        assert_eq!(city("fra24s05-in-f14.1e100.net"), "Frankfurt");
        assert_eq!(city("khi08s04-in-f10.1e100.net."), "Karachi");
        assert_eq!(city("pnfraa-ac-in-f3.1e100.net"), "Frankfurt");
        assert_eq!(city("wq-in-f94.1e100.net"), "");
        assert_eq!(city("server-18-66-147-5.SIN2-P4.r.cloudfront.net"), "Singapore");
        assert_eq!(city("edge-star-mini-shv-01-dxb1.facebook.com"), "Dubai");
        assert_eq!(city("ipv4-c012-lhr001-ix.1.oca.nflxvideo.net"), "London");
        assert_eq!(city("uklon5-vip-bx-003.aaplimg.com"), "London");
        // a code of an airport in the name of anybody else means nothing
        assert_eq!(city("fra24.example.com"), "");
    }

    #[test]
    fn the_time_zone_names_the_home() {
        let book = book();
        let home = |words: &str, country: &str| book.home(words, country).map(|place| book.name(place)).unwrap_or_default();
        assert_eq!(home("(UTC+05:00) Islamabad, Karachi", "PK"), "Karachi, Pakistan");
        assert_eq!(home("(UTC+01:00) Amsterdam, Berlin, Bern, Rome, Stockholm, Vienna", "DE"), "Berlin, Germany");
        assert_eq!(home("(UTC+01:00) Amsterdam, Berlin, Bern, Rome, Stockholm, Vienna", "AT"), "Vienna, Austria");
        assert_eq!(home("Asia/Karachi", ""), "Karachi, Pakistan");
        assert_eq!(home("something else", "FR"), "Paris, France");
        assert_eq!(home("", ""), "");
        assert_eq!(book.nearest(52.5, 13.4).map(|place| book.short_name(place).to_owned()).as_deref(), Some("Berlin"));
        assert!((kilometres((52.52, 13.4), (48.86, 2.35)) - 878.0).abs() < 10.0);
    }

    #[test]
    fn the_book_is_complete_and_goes_again() {
        let book = book();
        assert!(book.countries.len() > 200 && book.cities.len() > 1_000 && book.codes.len() > 900);
        assert!(book.v4.len() > 200_000 && book.v6.len() > 50_000);
        assert!(book.v4.windows(2).all(|pair| pair[0].0 < pair[1].0) && book.v6.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(book.codes.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }
}

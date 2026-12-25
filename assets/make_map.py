#!/usr/bin/env python3
"""Makes assets/world.bin and assets/places.bin: the world map of the network page and where addresses are.

usage: python assets/make_map.py <folder for the downloads>

Sources, all free to use:
- Natural Earth (public domain): coastlines, lakes, borders, countries, cities. naturalearthdata.com
- OurAirports (public domain): the codes of airports, which operators put into the names of their servers
- the lists of the five registries (RIPE NCC, ARIN, APNIC, LACNIC, AFRINIC): the country an address was given to
- the lists that AWS, Google Cloud, Microsoft Azure, Oracle Cloud, Cloudflare and Fastly publish: their regions
- the geofeeds (RFC 8805) in which network operators say where their addresses are, collected by geolocatemuch.com
"""
import csv
import io
import ipaddress
import json
import math
import re
import struct
import sys
import unicodedata
import urllib.request
import zlib
from collections import Counter, defaultdict
from pathlib import Path

NATURAL = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/"
SOURCES = {
    "land50.json": NATURAL + "ne_50m_land.geojson",
    "lakes50.json": NATURAL + "ne_50m_lakes.geojson",
    "borders50.json": NATURAL + "ne_50m_admin_0_boundary_lines_land.geojson",
    "cities10.json": NATURAL + "ne_10m_populated_places_simple.geojson",
    "countries50.json": NATURAL + "ne_50m_admin_0_countries.geojson",
    "airports.csv": "https://davidmegginson.github.io/ourairports-data/airports.csv",
    "ripencc.txt": "https://ftp.ripe.net/pub/stats/ripencc/delegated-ripencc-extended-latest",
    "arin.txt": "https://ftp.ripe.net/pub/stats/arin/delegated-arin-extended-latest",
    "apnic.txt": "https://ftp.ripe.net/pub/stats/apnic/delegated-apnic-extended-latest",
    "lacnic.txt": "https://ftp.ripe.net/pub/stats/lacnic/delegated-lacnic-extended-latest",
    "afrinic.txt": "https://ftp.ripe.net/pub/stats/afrinic/delegated-afrinic-extended-latest",
    "aws.json": "https://ip-ranges.amazonaws.com/ip-ranges.json",
    "google-cloud.json": "https://www.gstatic.com/ipranges/cloud.json",
    "oracle.json": "https://docs.oracle.com/en-us/iaas/tools/public_ip_ranges.json",
    "digitalocean.csv": "https://digitalocean.com/geo/google.csv",
    "linode.csv": "https://geoip.linode.com/",
    "vultr.json": "https://geofeed.constant.com/?json",
    "cloudflare4.txt": "https://www.cloudflare.com/ips-v4",
    "cloudflare6.txt": "https://www.cloudflare.com/ips-v6",
    "fastly.json": "https://api.fastly.com/public-ip-list",
    "geofeeds.csv": "https://geolocatemuch.com/geofeeds/validated-all.csv",
}
AZURE_PAGE = "https://www.microsoft.com/en-us/download/details.aspx?id=56519"

AWS = {
    "us-east-1": "US Ashburn", "us-east-2": "US Columbus", "us-west-1": "US San Jose", "us-west-2": "US Boardman", "us-gov-east-1": "US Columbus",
    "us-gov-west-1": "US Boardman", "ca-central-1": "CA Montreal", "ca-west-1": "CA Calgary", "eu-west-1": "IE Dublin", "eu-west-2": "GB London",
    "eu-west-3": "FR Paris", "eu-central-1": "DE Frankfurt", "eu-central-2": "CH Zurich", "eu-north-1": "SE Stockholm", "eu-south-1": "IT Milan",
    "eu-south-2": "ES Zaragoza", "eusc-de-east-1": "DE Berlin", "ap-south-1": "IN Mumbai", "ap-south-2": "IN Hyderabad", "ap-southeast-1": "SG Singapore",
    "ap-southeast-2": "AU Sydney", "ap-southeast-3": "ID Jakarta", "ap-southeast-4": "AU Melbourne", "ap-southeast-5": "MY Kuala Lumpur",
    "ap-southeast-6": "NZ Auckland", "ap-southeast-7": "TH Bangkok", "ap-northeast-1": "JP Tokyo", "ap-northeast-2": "KR Seoul", "ap-northeast-3": "JP Osaka",
    "ap-east-1": "HK Hong Kong", "ap-east-2": "TW Taipei", "me-south-1": "BH Manama", "me-central-1": "AE Dubai", "il-central-1": "IL Tel Aviv-Yafo",
    "af-south-1": "ZA Cape Town", "sa-east-1": "BR Sao Paulo", "sa-west-1": "CL Santiago", "mx-central-1": "MX Queretaro", "cn-north-1": "CN Beijing",
    "cn-northwest-1": "CN Yinchuan",
}
GOOGLE = {
    "us-central1": "US Council Bluffs", "us-east1": "US Charleston", "us-east4": "US Ashburn", "us-east5": "US Columbus", "us-south1": "US Dallas",
    "us-west1": "US Portland", "us-west2": "US Los Angeles", "us-west3": "US Salt Lake City", "us-west4": "US Las Vegas", "northamerica-northeast1": "CA Montreal",
    "northamerica-northeast2": "CA Toronto", "northamerica-south1": "MX Queretaro", "southamerica-east1": "BR Sao Paulo", "southamerica-west1": "CL Santiago",
    "europe-west1": "BE Brussels", "europe-west2": "GB London", "europe-west3": "DE Frankfurt", "europe-west4": "NL Groningen", "europe-west6": "CH Zurich",
    "europe-west8": "IT Milan", "europe-west9": "FR Paris", "europe-west10": "DE Berlin", "europe-west12": "IT Turin", "europe-central2": "PL Warsaw",
    "europe-north1": "FI Helsinki", "europe-north2": "SE Stockholm", "europe-southwest1": "ES Madrid", "asia-east1": "TW Taichung", "asia-east2": "HK Hong Kong",
    "asia-northeast1": "JP Tokyo", "asia-northeast2": "JP Osaka", "asia-northeast3": "KR Seoul", "asia-south1": "IN Mumbai", "asia-south2": "IN New Delhi",
    "asia-southeast1": "SG Singapore", "asia-southeast2": "ID Jakarta", "asia-southeast3": "TH Bangkok", "australia-southeast1": "AU Sydney",
    "australia-southeast2": "AU Melbourne", "me-central1": "QA Doha", "me-central2": "SA Dammam", "me-west1": "IL Tel Aviv-Yafo", "africa-south1": "ZA Johannesburg",
}
AZURE = {
    "eastus": "US Ashburn", "eastus2": "US Ashburn", "eastus2euap": "US Ashburn", "eastus3": "US Atlanta", "southeastus": "US Atlanta", "centralus": "US Des Moines",
    "centraluseuap": "US Des Moines", "northcentralus": "US Chicago", "southcentralus": "US San Antonio", "westus": "US San Francisco", "westus2": "US Quincy",
    "westus3": "US Phoenix", "southwestus": "US Phoenix", "westcentralus": "US Cheyenne", "canadacentral": "CA Toronto", "canadaeast": "CA Quebec",
    "brazilsouth": "BR Sao Paulo", "brazilsoutheast": "BR Rio de Janeiro", "brazilse": "BR Rio de Janeiro", "northeurope": "IE Dublin", "westeurope": "NL Amsterdam",
    "uksouth": "GB London", "ukwest": "GB Cardiff", "francecentral": "FR Paris", "centralfrance": "FR Paris", "francesouth": "FR Marseille", "southfrance": "FR Marseille",
    "germanywestcentral": "DE Frankfurt", "germanywc": "DE Frankfurt", "germanynorth": "DE Berlin", "germanyn": "DE Berlin", "switzerlandnorth": "CH Zurich",
    "switzerlandn": "CH Zurich", "switzerlandwest": "CH Geneva", "switzerlandw": "CH Geneva", "norwayeast": "NO Oslo", "norwaye": "NO Oslo", "norwaywest": "NO Stavanger",
    "norwayw": "NO Stavanger", "swedencentral": "SE Gavle", "swedensouth": "SE Malmo", "polandcentral": "PL Warsaw", "italynorth": "IT Milan", "spaincentral": "ES Madrid",
    "austriaeast": "AT Vienna", "belgiumcentral": "BE Brussels", "denmarkeast": "DK Kobenhavn", "eastasia": "HK Hong Kong", "southeastasia": "SG Singapore",
    "japaneast": "JP Tokyo", "japanwest": "JP Osaka", "koreacentral": "KR Seoul", "koreasouth": "KR Busan", "centralindia": "IN Pune", "southindia": "IN Chennai",
    "westindia": "IN Mumbai", "jioindiawest": "IN Rajkot", "jioindiacentral": "IN Nagpur", "australiaeast": "AU Sydney", "australiasoutheast": "AU Melbourne",
    "australiacentral": "AU Canberra", "australiacentral2": "AU Canberra", "uaenorth": "AE Dubai", "uaecentral": "AE Abu Dhabi", "southafricanorth": "ZA Johannesburg",
    "southafricawest": "ZA Cape Town", "qatarcentral": "QA Doha", "saudiarabiaeast": "SA Dammam", "israelcentral": "IL Tel Aviv-Yafo", "mexicocentral": "MX Queretaro",
    "newzealandnorth": "NZ Auckland", "indonesiacentral": "ID Jakarta", "malaysiawest": "MY Kuala Lumpur", "malaysiasouth": "MY Johor Bahru", "chilecentral": "CL Santiago",
    "chilec": "CL Santiago", "taiwannorth": "TW Taipei", "taiwannorthwest": "TW Taipei",
}
# Oracle names its regions after cities; these are written differently or are small
ORACLE = {
    "sanjose": "San Jose", "saltlake": "Salt Lake City", "vinhedo": "Campinas", "kulai": "Johor Bahru", "lenexa": "Kansas City", "shawnee": "Oklahoma City",
    "delhi": "New Delhi", "pathumthani": "Bangkok", "jovanovac": "Kragujevac", "saopaulo": "Sao Paulo", "riodejaneiro": "Rio de Janeiro", "abudhabi": "Abu Dhabi",
    "sanantonio": "San Antonio", "desmoines": "Des Moines",
}
# homes of large data centres that are too small for the list of cities
MORE_CITIES = [
    ("Ashburn", "US", 39.04, -77.49), ("Council Bluffs", "US", 41.26, -95.86), ("Boardman", "US", 45.84, -119.70), ("Quincy", "US", 47.23, -119.85),
    ("Falkenstein", "DE", 50.48, 12.37), ("Gravelines", "FR", 50.99, 2.13), ("Queretaro", "MX", 20.59, -100.39),
]

# codes for cities with several airports, which operators use as well
METRO = {
    "lon": "GB London", "nyc": "US New York", "par": "FR Paris", "chi": "US Chicago", "was": "US Ashburn", "mil": "IT Milan", "rom": "IT Rome", "mow": "RU Moscow",
    "tyo": "JP Tokyo", "osa": "JP Osaka", "sel": "KR Seoul", "bjs": "CN Beijing", "sao": "BR Sao Paulo", "rio": "BR Rio de Janeiro", "bue": "AR Buenos Aires",
    "sto": "SE Stockholm", "buh": "RO Bucharest", "yto": "CA Toronto", "ymq": "CA Montreal", "dal": "US Dallas", "tci": "ES Santa Cruz de Tenerife",
}

COUNTRY = 40_000  # places from here on are whole countries
EDGE = 0xFFFE  # the same address answers from many places
NONE = 0xFFFF


def download(folder):
    folder.mkdir(parents=True, exist_ok=True)

    def get(address):
        request = urllib.request.Request(address, headers={"User-Agent": "Mozilla/5.0 (map data for Pulse, an open-source program)"})
        with urllib.request.urlopen(request, timeout=120) as answer:
            return answer.read()

    for name, address in SOURCES.items():
        if not (folder / name).exists():
            print("loading", name)
            (folder / name).write_bytes(get(address))
    if not (folder / "azure.json").exists():
        page = get(AZURE_PAGE).decode("utf-8", "replace")
        link = re.search(r"https://download\.microsoft\.com/[^\"']+ServiceTags_Public_\d+\.json", page)
        (folder / "azure.json").write_bytes(get(link.group(0)))


def plain(name):
    """Letters only, without accents, for comparing names of cities."""
    folded = unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode().lower()
    folded = re.sub(r"\b(city|municipality|metropolitan|district|province|prefecture|greater)\b", " ", folded)
    folded = folded.replace("saint ", "st ").replace("st. ", "st ").replace("sankt ", "st ")
    return re.sub(r"[^a-z]", "", folded)


def kilometres(a, b):
    lat1, lon1, lat2, lon2 = map(math.radians, (a["lat"], a["lon"], b["lat"], b["lon"]))
    h = math.sin((lat2 - lat1) / 2) ** 2 + math.cos(lat1) * math.cos(lat2) * math.sin((lon2 - lon1) / 2) ** 2
    return 2 * 6371 * math.asin(min(1, math.sqrt(h)))


class Cities:
    """All cities, and the larger one that stands for the small ones around it."""

    def __init__(self, folder):
        self.all = []
        self.by_name = {}
        for feature in read_json(folder / "cities10.json")["features"]:
            facts = feature["properties"]
            names = {facts["name"], facts.get("nameascii") or "", *(facts.get("namealt") or "").replace("|", ",").split(",")}
            self.add(facts["name"], facts.get("iso_a2") or "", facts["latitude"], facts["longitude"], facts.get("pop_max") or 0, facts.get("scalerank") or 9, names)
            self.all[-1]["land"] = facts.get("adm0name") or ""
        for name, iso, lat, lon in MORE_CITIES:
            if (iso, plain(name)) not in self.by_name:
                self.add(name, iso, lat, lon, 1_000_000, 3, {name})
        self.hubs = defaultdict(list)
        for number, city in enumerate(self.all):
            if city["iso"] not in ("", "-99") and (city["rank"] <= 3 or city["pop"] >= 900_000):
                self.hubs[city["iso"]].append(number)
        self.hub = [self.hub_for(number) for number in range(len(self.all))]

    def add(self, name, iso, lat, lon, pop, rank, names):
        number = len(self.all)
        self.all.append({"name": name, "iso": iso, "lat": lat, "lon": lon, "pop": pop, "rank": rank})
        for other in names:
            key = (iso, plain(other))
            if key[1] and (key not in self.by_name or self.all[self.by_name[key]]["pop"] < pop):
                self.by_name[key] = number

    def hub_for(self, number, reach=170):
        city = self.all[number]
        near = []
        for hub in self.hubs.get(city["iso"], []):
            far = kilometres(city, self.all[hub])
            if far <= reach:
                near.append((far / (1 + math.log10(max(self.all[hub]["pop"], 1000)) / 3), hub))
        return min(near)[1] if near else number

    def find(self, iso, name):
        """The city, or the larger one near it."""
        number = self.by_name.get((iso, plain(name)))
        if number is None:
            number = self.by_name.get((iso, plain(name.replace("ue", "u").replace("oe", "o").replace("ae", "a"))))
        return None if number is None else self.hub[number]

    def anywhere(self, name):
        found = [n for n, city in enumerate(self.all) if plain(city["name"]) == plain(name)]
        return self.hub[max(found, key=lambda n: self.all[n]["pop"])] if found else None

    def of(self, words):
        iso, name = words.split(" ", 1)
        number = self.find(iso, name)
        return number if number is not None else self.anywhere(name)


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def clouds(folder, cities):
    """(network, place) of the big providers."""
    out = []
    aws = read_json(folder / "aws.json")
    for entry in aws["prefixes"] + aws["ipv6_prefixes"]:
        place = EDGE if entry["region"] == "GLOBAL" else cities.of(AWS[entry["region"]]) if entry["region"] in AWS else None
        out.append((entry.get("ip_prefix") or entry["ipv6_prefix"], place))
    for entry in read_json(folder / "google-cloud.json")["prefixes"]:
        place = EDGE if entry["scope"] == "global" else cities.of(GOOGLE[entry["scope"]]) if entry["scope"] in GOOGLE else None
        out.append((entry.get("ipv4Prefix") or entry["ipv6Prefix"], place))
    azure = read_json(folder / "azure.json")["values"]
    for value in azure:
        region = value["properties"]["region"]
        if value["name"].startswith("AzureCloud.") and region in AZURE:
            out += [(prefix, cities.of(AZURE[region])) for prefix in value["properties"]["addressPrefixes"]]
    for value in azure:
        if value["name"].startswith("AzureFrontDoor.") or value["name"] == "AzureTrafficManager":
            out += [(prefix, EDGE) for prefix in value["properties"]["addressPrefixes"]]
    for region in read_json(folder / "oracle.json")["regions"]:
        word = "-".join(region["region"].split("-")[1:-1])
        out += [(cidr["cidr"], cities.anywhere(ORACLE.get(word, word))) for cidr in region["cidrs"]]
    for name in ("cloudflare4.txt", "cloudflare6.txt"):
        out += [(line.strip(), EDGE) for line in (folder / name).read_text().splitlines() if line.strip()]
    fastly = read_json(folder / "fastly.json")
    out += [(prefix, EDGE) for prefix in fastly["addresses"] + fastly["ipv6_addresses"]]
    return sorted(((prefix, place) for prefix, place in out if place is not None), key=lambda item: int(item[0].split("/")[1]))


def feeds(folder):
    """(network, country, region, city) as the operators wrote them."""
    out = []
    for name in ("geofeeds.csv", "digitalocean.csv", "linode.csv"):
        for row in csv.reader(io.StringIO((folder / name).read_text(encoding="utf-8"))):
            row = [cell.strip() for cell in row] + [""] * 5
            if row[0] and not row[0].startswith("#"):
                out.append((row[0], row[1].upper(), row[2], row[3]))
    out += [(row["ip_prefix"], row["alpha2code"], row["region"], row["city"]) for row in read_json(folder / "vultr.json")["subnets"]]
    return out


def flatten(networks, bits):
    """Nested networks become a row of (first address, place); the most specific one counts, and what nobody
    uses goes to the one before it."""
    best = {}
    for first, length, place in networks:
        length = min(length, bits)
        best[(first >> (bits - length) << (bits - length), length)] = place
    row, stack, at = [], [], 0

    def put(first, place):
        if not row or row[-1][1] != place:
            row.append((first, place))

    for (first, length), place in sorted(best.items()):
        while stack and stack[-1][0] <= first:
            end, done = stack.pop()
            if end > at:
                put(at, done)
                at = end
        if stack and first > at:
            put(at, stack[-1][1])
        at = max(at, first)
        stack.append((first + (1 << (bits - length)), place))
    while stack:
        end, done = stack.pop()
        if end > at:
            put(at, done)
            at = end
    return row


def varint(value):
    out = bytearray()
    while value >= 0x80:
        out.append(value & 0x7F | 0x80)
        value >>= 7
    out.append(value)
    return bytes(out)


def signed(value):
    return varint(value * 2 if value >= 0 else -value * 2 - 1)


def words(text):
    data = text.encode("utf-8")
    return varint(len(data)) + data


def places(folder):
    cities = Cities(folder)
    countries, largest = {}, {}
    for feature in read_json(folder / "countries50.json")["features"]:
        facts = feature["properties"]
        iso, people = facts.get("ISO_A2_EH"), facts.get("POP_EST") or 0
        # small islands share the code of their country
        if iso and iso != "-99" and people > largest.get(iso, -1):
            largest[iso] = people
            countries[iso] = (facts["NAME_LONG"], facts["LABEL_Y"], facts["LABEL_X"])
    # islands and other parts of a country with a code of their own
    for city in sorted(cities.all, key=lambda city: -city["pop"]):
        if len(city["iso"]) == 2 and city["iso"] != "-9" and city["iso"] not in countries and city.get("land"):
            countries[city["iso"]] = (city["land"], city["lat"], city["lon"])
    codes = sorted(countries)
    number_of = {code: COUNTRY + i for i, code in enumerate(codes)}

    # from the least to the most exact: the registries, the operators, the clouds
    v4, v6 = [], []
    for name in ("ripencc", "arin", "apnic", "lacnic", "afrinic"):
        for line in (folder / f"{name}.txt").read_text(encoding="utf-8", errors="replace").splitlines():
            parts = line.split("|")
            if len(parts) < 7 or parts[6] not in ("allocated", "assigned") or parts[1].upper() not in number_of:
                continue
            place = number_of[parts[1].upper()]
            if parts[2] == "ipv6":
                v6.append((int(ipaddress.IPv6Address(parts[3])) >> 80, int(parts[4]), place))
            elif parts[2] == "ipv4":
                first = ipaddress.IPv4Address(parts[3])
                for network in ipaddress.summarize_address_range(first, first + int(parts[4]) - 1):
                    if network.prefixlen <= 24:
                        v4.append((int(network.network_address) >> 8, network.prefixlen, place))

    cloud = clouds(folder, cities)
    every = [ipaddress.ip_network(prefix, strict=False) for prefix, place in cloud if place == EDGE]
    # the exits of relays say where their users are, not where a server is
    relays = [n for n in every if n.version == 4 and n.prefixlen <= 20] + [ipaddress.ip_network("172.224.0.0/12"), ipaddress.ip_network("140.248.0.0/16")]
    relayed = set()
    for network in relays:
        first = int(network.network_address) >> 8
        relayed.update(range(first, first + max(1, network.num_addresses >> 8)))

    rows = feeds(folder)
    votes = defaultdict(Counter)
    for _, iso, region, city in rows:
        if region and city:
            number = cities.find(iso, city)
            if number is not None:
                votes[region][number] += 1
    main_city = {region: count.most_common(1)[0][0] for region, count in votes.items()}
    small = defaultdict(Counter)
    for prefix, iso, region, city in rows:
        place = cities.find(iso, city) if city else None
        if place is None:
            place = main_city.get(region, number_of.get(iso))
        if place is None:
            continue
        network = ipaddress.ip_network(prefix, strict=False)
        if network.version == 6:
            if network.prefixlen <= 40:
                v6.append((int(network.network_address) >> 80, network.prefixlen, place))
            continue
        block = int(network.network_address) >> 8
        if block in relayed:
            continue
        if network.prefixlen <= 24:
            v4.append((block, network.prefixlen, place))
        else:
            small[block][place] += network.num_addresses
    for block, count in small.items():
        place, addresses = count.most_common(1)[0]
        if sum(count.values()) >= 48 and addresses * 2 > sum(count.values()):
            v4.append((block, 24, place))
    for prefix, place in cloud:
        network = ipaddress.ip_network(prefix, strict=False)
        if network.version == 4:
            v4.append((int(network.network_address) >> 8, min(network.prefixlen, 24), place))
        else:
            v6.append((int(network.network_address) >> 80, min(network.prefixlen, 48), place))
    v4, v6 = flatten(v4, 24), flatten(v6, 48)

    # the cities that are needed: where addresses are, and every larger one for "you are here"
    used = {place for _, place in v4 + v6 if place < COUNTRY}
    airports = {}
    for row in csv.DictReader(io.StringIO((folder / "airports.csv").read_text(encoding="utf-8"))):
        code, iso = row["iata_code"].lower(), row["iso_country"]
        if len(code) == 3 and code.isalpha() and iso in number_of and row["type"] in ("large_airport", "medium_airport") and row["scheduled_service"] == "yes":
            here = {"lat": float(row["latitude_deg"]), "lon": float(row["longitude_deg"])}
            near = [(kilometres(here, cities.all[n]), n) for n in cities.hubs.get(iso, [])]
            if near and min(near)[0] < 120:
                airports[code] = min(near)[1]
    for code, city in METRO.items():
        airports.setdefault(code, cities.of(city))
    used |= set(airports.values())
    used |= {n for n, city in enumerate(cities.all) if city["iso"] in number_of and (city["pop"] >= 500_000 or city["rank"] <= 3)}
    listed = sorted(used, key=lambda n: -cities.all[n]["pop"])
    new_number = {n: i for i, n in enumerate(listed)}

    out = bytearray(varint(len(codes)))
    for code in codes:
        name, lat, lon = countries[code]
        out += code.encode() + struct.pack("<hh", round(lat * 100), round(lon * 100)) + words(name)
    out += varint(len(listed))
    for n in listed:
        city = cities.all[n]
        out += bytes([codes.index(city["iso"])]) + struct.pack("<hh", round(city["lat"] * 100), round(city["lon"] * 100)) + words(city["name"])
    out += varint(len(airports))
    for code, n in sorted(airports.items()):
        out += code.encode() + struct.pack("<H", new_number[n])

    # 0 = the same address in many places, then the cities, then the countries
    def final(place):
        return 0 if place == EDGE else 1 + new_number[place] if place < COUNTRY else 1 + len(listed) + place - COUNTRY

    order = [place for place, _ in Counter(final(place) for _, place in v4 + v6).most_common()]
    rank = {place: i for i, place in enumerate(order)}
    out += varint(len(order)) + b"".join(varint(place) for place in order)
    for row in (v4, v6):
        out += varint(len(row))
        last = 0
        for first, _ in row:
            out += varint(first - last)
            last = first
        out += b"".join(varint(rank[final(place)]) for _, place in row)
    print(f"{len(codes)} countries, {len(listed)} cities, {len(airports)} airports, {len(v4)} + {len(v6)} ranges")
    return bytes(out)


def simplify(points, tolerance):
    """Leaves out the points that lie on the line between the others (Douglas-Peucker)."""
    keep = {0, len(points) - 1}
    stack = [(0, len(points) - 1)]
    while stack:
        first, last = stack.pop()
        (x1, y1), (x2, y2) = points[first], points[last]
        dx, dy = x2 - x1, y2 - y1
        length = math.hypot(dx, dy)
        worst, at = tolerance, None
        for i in range(first + 1, last):
            x, y = points[i]
            far = math.hypot(x - x1, y - y1) if length < 1e-9 else abs(dx * (y1 - y) - (x1 - x) * dy) / length
            if far > worst:
                worst, at = far, i
        if at is not None:
            keep.add(at)
            stack += [(first, at), (at, last)]
    return [points[i] for i in sorted(keep)]


def area(ring):
    return abs(sum(x1 * y2 - x2 * y1 for (x1, y1), (x2, y2) in zip(ring, ring[1:] + ring[:1]))) / 2


def lines(parts):
    """The points of each line as steps in hundredths of a degree."""
    out = bytearray(varint(len(parts)))
    for points in parts:
        steps, last = [], (0, 0)
        for x, y in points:
            here = (round(x * 100), round(y * 100))
            if not steps or here != last:
                steps.append((here[0] - last[0], here[1] - last[1]))
            last = here
        out += varint(len(steps)) + b"".join(signed(dx) + signed(dy) for dx, dy in steps)
    return bytes(out)


def shapes(path):
    for feature in read_json(path)["features"]:
        geometry = feature["geometry"]
        parts = geometry["coordinates"] if geometry["type"].startswith("Multi") else [geometry["coordinates"]]
        yield from ([[tuple(p[:2]) for p in ring] for ring in part] if geometry["type"].endswith("Polygon") else [[tuple(p[:2]) for p in part]] for part in parts)


def world(folder):
    shores = [simplify(ring, 0.03) for polygon in shapes(folder / "land50.json") for ring in polygon]
    shores = [ring for ring in shores if len(ring) >= 4 and area(ring) > 0.008]
    lakes = [simplify(polygon[0], 0.03) for polygon in shapes(folder / "lakes50.json") if area(polygon[0]) > 0.25]
    borders = [simplify(line[0], 0.05) for line in shapes(folder / "borders50.json")]
    lights = []
    for feature in read_json(folder / "cities10.json")["features"]:
        facts = feature["properties"]
        if facts.get("pop_max"):
            strength = round((math.log10(max(facts["pop_max"], 1)) - 3.0) * 3.5)
            lights.append((round(facts["longitude"] * 100), round(facts["latitude"] * 100), min(15, max(0, strength))))
    out = bytearray(lines(shores) + lines(lakes) + lines(borders) + varint(len(lights)))
    last = -18_000
    for x, y, strength in sorted(lights):
        out += varint(x - last) + struct.pack("<hB", y, strength)
        last = x
    print(f"{len(shores)} shores, {len(lakes)} lakes, {len(borders)} borders, {len(lights)} lights")
    return bytes(out)


def main():
    folder = Path(sys.argv[1])
    download(folder)
    for name, data in (("world.bin", world(folder)), ("places.bin", places(folder))):
        packed = zlib.compress(data, 9)
        Path(__file__).with_name(name).write_bytes(packed)
        print(f"{name}: {len(data):,} -> {len(packed):,} bytes")


if __name__ == "__main__":
    main()

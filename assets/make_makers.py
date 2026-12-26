"""Packs the public list of the makers of network devices into makers.bin.

The IEEE gives every maker one or more beginnings of hardware addresses (24, 28 or 36 bits long) and
publishes them without a copyright: https://standards-oui.ieee.org (oui.csv, mam.csv, oui36.csv).

    python make_makers.py <folder with the three files>

The file holds, compressed with zlib: the number of bytes of the names, the names in the order of how
often they are used, one per line, and then for each of the three lengths the number of entries and for
each entry the distance from the last one and the number of its name. Numbers have seven bits per byte.
"""

import csv
import re
import sys
import zlib
from collections import Counter
from pathlib import Path

FILES = [("oui.csv", 24), ("mam.csv", 28), ("oui36.csv", 36)]

# what everybody calls them; the first beginning that fits counts
SHORT = [
    ("huawei", "Huawei"),
    ("samsung", "Samsung"),
    ("apple", "Apple"),
    ("xiaomi", "Xiaomi"),
    ("beijing xiaomi", "Xiaomi"),
    ("guangdong oppo", "OPPO"),
    ("oneplus", "OnePlus"),
    ("vivo mobile", "vivo"),
    ("realme", "realme"),
    ("honor device", "Honor"),
    ("tecno mobile", "TECNO"),
    ("infinix", "Infinix"),
    ("itel mobile", "itel"),
    ("motorola mobility", "Motorola"),
    ("hmd global", "HMD (Nokia)"),
    ("google", "Google"),
    ("amazon", "Amazon"),
    ("microsoft", "Microsoft"),
    ("sony interactive", "Sony PlayStation"),
    ("sony", "Sony"),
    ("nintendo", "Nintendo"),
    ("lg electronics", "LG"),
    ("lg innotek", "LG"),
    ("tp-link", "TP-Link"),
    ("d-link", "D-Link"),
    ("zte", "ZTE"),
    ("cisco", "Cisco"),
    ("intel cor", "Intel"),
    ("hon hai", "Foxconn"),
    ("cloud network technology", "Foxconn"),
    ("hewlett packard enterprise", "HPE"),
    ("hewlett packard", "HP"),
    ("hp inc", "HP"),
    ("dell", "Dell"),
    ("asustek", "ASUS"),
    ("lcfc", "Lenovo"),
    ("lenovo", "Lenovo"),
    ("wistron", "Wistron"),
    ("micro-star", "MSI"),
    ("giga-byte", "Gigabyte"),
    ("acer", "Acer"),
    ("msi", "MSI"),
    ("espressif", "Espressif"),
    ("tuya", "Tuya"),
    ("raspberry", "Raspberry Pi"),
    ("synology", "Synology"),
    ("qnap", "QNAP"),
    ("western digital", "Western Digital"),
    ("hangzhou hikvision", "Hikvision"),
    ("zhejiang dahua", "Dahua"),
    ("avm", "AVM (Fritz!Box)"),
    ("netgear", "NETGEAR"),
    ("ubiquiti", "Ubiquiti"),
    ("routerboard", "MikroTik"),
    ("mikrotik", "MikroTik"),
    ("fiberhome", "FiberHome"),
    ("tenda", "Tenda"),
    ("shenzhen tenda", "Tenda"),
    ("mercury", "Mercury"),
    ("seiko epson", "Epson"),
    ("canon", "Canon"),
    ("brother", "Brother"),
    ("philips lighting", "Philips Hue"),
    ("signify", "Philips Hue"),
    ("sonos", "Sonos"),
    ("roku", "Roku"),
    ("bose", "Bose"),
    ("nvidia", "NVIDIA"),
    ("realtek", "Realtek"),
    ("azurewave", "AzureWave"),
    ("liteon", "Lite-On"),
    ("lite-on", "Lite-On"),
    ("murata", "Murata"),
    ("tcl", "TCL"),
    ("tct mobile", "TCL"),
    ("hisense", "Hisense"),
    ("qingdao haier", "Haier"),
    ("haier", "Haier"),
    ("gd midea", "Midea"),
    ("new h3c", "H3C"),
    ("hangzhou h3c", "H3C"),
    ("ezviz", "EZVIZ"),
    ("hangzhou ezviz", "EZVIZ"),
    ("texas instruments", "Texas Instruments"),
    ("juniper", "Juniper"),
    ("nokia", "Nokia"),
    ("vmware", "VMware (virtual)"),
    ("parallels", "Parallels (virtual)"),
    ("xensource", "Xen (virtual)"),
    ("pcs systemtechnik", "VirtualBox (virtual)"),
]

# words at the end of a name that say nothing about who it is
ENDINGS = r"""(incorporated|corporation|corporate|company|limited|international|inc|corp|cor|co|ltd|llc|gmbh|ag|sa|sas|srl|spa|s r l|s p a|bv|b v|nv|n v|ab|as|a s|oy|oyj|kg|kgaa|plc|pte|pty|pvt|private|sdn|bhd|kk|k k|kft|sro|s r o|doo|zoo|z o o|sp|ooo|jsc|ltda|sl|s l|slu|lp|llp|mbh|m b h|e k|ek|ug|aps|gesmbh|cokg|holdings|holding|group)"""


def plain(name):
    """The name without its legal form, and not in capital letters only."""
    lower = name.lower()
    for beginning, short in SHORT:
        if lower.startswith(beginning):
            return short
    text = name.replace("\uff0c", ",").replace("\u3002", ".")
    text = re.sub(r"\s*\(.*?\)\s*", " ", text)
    text = re.sub(r"[,.]", " ", text)
    text = " ".join(text.split())
    while True:
        cut = re.sub(rf"[\s&-]+{ENDINGS}$", "", text, flags=re.IGNORECASE)
        cut = re.sub(r"\s+(and|&)$", "", cut, flags=re.IGNORECASE)
        if cut == text or len(cut) < 2:
            break
        text = cut
    words = [word.capitalize() if word.isupper() and len(word) > 4 and word.isalpha() else word for word in text.split()]
    text = " ".join(words)
    if len(text) > 34:
        text = text[:35].rsplit(" ", 1)[0]
    return text or name


def number(value):
    out = bytearray()
    while True:
        part = value & 0x7F
        value >>= 7
        if value:
            out.append(part | 0x80)
        else:
            out.append(part)
            return bytes(out)


def main(folder):
    entries = {}
    for name, bits in FILES:
        found = {}
        with open(Path(folder) / name, encoding="utf-8", errors="replace", newline="") as source:
            reader = csv.reader(source)
            next(reader)
            for row in reader:
                maker = " ".join(row[2].split())
                # these beginnings are cut into smaller ones, which stand in the other two files
                if maker in ("IEEE Registration Authority", "Private", ""):
                    continue
                found[int(row[1], 16)] = plain(maker)
        entries[bits] = found
    often = Counter(name for found in entries.values() for name in found.values())
    names = [name for name, _ in sorted(often.items(), key=lambda item: (-item[1], item[0]))]
    place = {name: at for at, name in enumerate(names)}
    text = "\n".join(names).encode()
    data = bytearray(number(len(text)) + text)
    for _, bits in FILES:
        found = entries[bits]
        data += number(len(found))
        last = 0
        for prefix in sorted(found):
            data += number(prefix - last) + number(place[found[prefix]])
            last = prefix
    packed = zlib.compress(bytes(data), 9)
    target = Path(__file__).with_name("makers.bin")
    target.write_bytes(packed)
    print(f"{sum(map(len, entries.values()))} beginnings, {len(names)} makers, {len(data)} bytes, packed {len(packed)}")


if __name__ == "__main__":
    main(sys.argv[1])

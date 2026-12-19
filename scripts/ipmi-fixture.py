"""Generate OpenIPMI records for a simulated chassis with a single hot sensor."""


def checksum(data):
    return data + bytes([-sum(data) & 255])


def octets(data):
    return " ".join(map(hex, data))


def sensor(number, name, kind, unit, multiplier, reading):
    # IPMI full sensor record, positive linear conversion and three upper limits.
    body = bytearray(42)
    body[:9] = [0x20, 0, number, 7, 1, 0x67, 4, kind, 1]
    body[9:15] = [0x80, 0x0A, 0x40, 0x05, 0x38, 0]
    body[16] = unit
    body[19] = multiplier
    body[29] = 255
    body[31:34] = [95, 90, 80]
    body += bytes([0xC0 + len(name)]) + name.encode()
    record = bytes([number, 0, 0x51, 1, len(body)]) + body
    print("main_sdr_add 0x20", octets(record))
    print(f"sensor_add 0x20 0 {number} {kind} 1")
    print(f"sensor_set_threshold 0x20 0 {number} readable 111000 95 90 80 0 0 0")
    print(f"sensor_set_event_support 0x20 0 {number} 1 1 0", *["000111111000000"] * 4)
    print(f"sensor_set_value 0x20 0 {number} {reading} 0")


def inventory():
    product = bytearray([1, 0, 0])
    for value in ["Waypoint Labs", "Rack Server", "A200", "Rev 1", "LAB-0001", "RACK-A", ""]:
        product += bytes([0xC0 + len(value)]) + value.encode()
    product += b"\xc1"
    product += bytes((-(len(product) + 1)) % 8)
    product[1] = (len(product) + 1) // 8
    fru = checksum(bytes([1, 0, 0, 0, 1, 0, 0])) + checksum(product)
    print("mc_add_fru_data 0x20 0", len(fru), "data", octets(fru))


print("mc_setbmc 0x20")
print("mc_add 0x20 1 no-device-sdrs 1 2 0x12 0x8f 0x000157 0x0002")
print("mc_set_guid 0x20 00112233445566778899aabbccddeeff")
print("sel_enable 0x20 1024 0x0a")
print("sel_add 0x20 0x02 0 0 0 0 0x20 0 0x04 0x01 0x01 0x01 0x09 0 0")
sensor(1, "CPU temp", 1, 1, 1, 38)
sensor(2, "Inlet temp", 1, 1, 1, 24)
sensor(3, "System fan", 4, 18, 50, 75)
sensor(4, "Exhaust temp", 1, 1, 1, 86)
inventory()
print("mc_enable 0x20")

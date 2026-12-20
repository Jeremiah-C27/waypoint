package main

import (
	"context"
	"encoding/hex"
	"fmt"
	"math"
	"strings"
	"unicode"

	"github.com/bougou/go-ipmi/pkg/client"
	"github.com/bougou/go-ipmi/pkg/types"
)

type summary struct {
	ID     string   `json:"id"`
	On     bool     `json:"on"`
	Faults []string `json:"faults"`
	Fields []field  `json:"fields"`
}
type field struct {
	Name  string `json:"name"`
	Value string `json:"value"`
}
type sensorRow struct {
	Name   string `json:"name"`
	Kind   string `json:"kind"`
	Value  string `json:"value"`
	Status string `json:"status"`
}
type eventRow struct {
	ID       uint16 `json:"id"`
	Time     string `json:"time"`
	Source   string `json:"source"`
	Detail   string `json:"detail"`
	Severity string `json:"severity"`
}

func clean(s string) string {
	s = strings.Map(func(r rune) rune {
		if unicode.IsControl(r) || unicode.Is(unicode.Cf, r) {
			return -1
		}
		return r
	}, s)
	chars := []rune(strings.TrimSpace(s))
	return string(chars[:min(160, len(chars))])
}

func identity(ctx context.Context, c *client.Client) string {
	if system, err := c.GetSystemGUID(ctx); err == nil {
		if id := hex.EncodeToString(system.GUID[:]); validID(id) {
			return id
		}
	}
	if device, err := c.GetDeviceGUID(ctx); err == nil {
		if id := hex.EncodeToString(device.GUID[:]); validID(id) {
			return id
		}
	}
	return ""
}

func overview(ctx context.Context, c *client.Client, id string) reply {
	p, err := c.GetChassisStatus(ctx)
	if err != nil {
		return reply{Error: problem(err)}
	}
	s := &summary{ID: id, On: p.PowerIsOn, Faults: []string{}, Fields: []field{}}
	for _, f := range []struct {
		flag bool
		name string
	}{
		{p.PowerOverload, "Power overload"}, {p.PowerFault, "Power supply"}, {p.PowerControlFault, "Power control"},
		{p.InterLock, "Interlock"}, {p.CollingFanFault, "Cooling"}, {p.DriveFault, "Drive"}, {p.ChassisIntrusionActive, "Chassis intrusion"},
	} {
		if f.flag {
			s.Faults = append(s.Faults, f.name)
		}
	}
	b, err := c.GetDeviceID(ctx)
	if err == nil {
		s.Fields = append(s.Fields, field{"BMC firmware", b.FirmwareVersionStr()},
			field{"IPMI version", fmt.Sprintf("%d.%d", b.MajorIPMIVersion, b.MinorIPMIVersion)},
			field{"Manufacturer ID", fmt.Sprint(b.ManufacturerID)}, field{"Product ID", fmt.Sprintf("%#04x", b.ProductID)})
	}
	s.Fields = append(s.Fields, field{"After AC loss", p.PowerRestorePolicy.String()})
	info, selErr := c.GetSELInfo(ctx)
	if selErr == nil {
		s.Fields = append(s.Fields, field{"Event records", fmt.Sprint(info.Entries)})
		if info.OperationSupport.Overflow {
			s.Faults = append(s.Faults, "Event log overflow")
		}
	}
	return reply{Summary: s, Partial: err != nil || selErr != nil}
}

func describe(s *types.Sensor) sensorRow {
	name := clean(s.Name)
	if name == "" {
		name = fmt.Sprintf("Sensor #%02X", s.Number)
	}
	row := sensorRow{Name: name, Kind: s.SensorType.String(), Value: "—", Status: "na"}
	if !s.IsReadingValid() || s.ScanningDisabled || s.NotPresent {
		return row
	}
	if s.IsThreshold() {
		if math.IsNaN(s.Value) || math.IsInf(s.Value, 0) {
			return row
		}
		row.Value = clean(fmt.Sprintf("%g %s", math.Round(s.Value*1000)/1000, s.SensorUnit))
		row.Status = s.Status()
	} else {
		row.Status = "state"
		row.Value = clean(s.HumanStr())
		if row.Value == "" {
			row.Value = "No states asserted"
		}
	}
	return row
}

func sensors(ctx context.Context, c *client.Client) reply {
	info, err := c.GetSDRRepoInfo(ctx)
	if err != nil {
		return reply{Error: problem(err)}
	}
	r := reply{Sensors: []sensorRow{}}
	if info.RecordCount == 0 {
		return r
	}
	streamCtx, stop := context.WithCancel(ctx)
	defer stop()
	for entry := range c.GetSensorsStream(streamCtx) {
		if entry.Err != nil {
			if len(r.Sensors) == 0 {
				return reply{Error: problem(entry.Err)}
			}
			r.Partial = true
			break
		}
		if len(r.Sensors) == 512 {
			r.Partial = true
			break
		}
		r.Sensors = append(r.Sensors, describe(entry.Ok))
	}
	r.Partial = r.Partial || ctx.Err() != nil
	return r
}

func event(s *types.SEL) eventRow {
	row := eventRow{ID: s.RecordID, Source: "OEM", Detail: fmt.Sprintf("Vendor record 0x%02X", uint8(s.RecordType)), Severity: "Info"}
	if e := s.Standard; e != nil {
		if e.Timestamp.Unix() >= 0x20000000 {
			row.Time = e.Timestamp.UTC().Format("2006-01-02 15:04:05 UTC")
		}
		row.Source = fmt.Sprintf("%s #%02X", e.SensorType, uint8(e.SensorNumber))
		row.Detail = clean(e.EventString())
		if row.Detail == "" {
			row.Detail = fmt.Sprintf("Event type 0x%02X", uint8(e.EventReadingType))
		}
		if e.EventDir == types.EventDirDeassertion {
			row.Detail = "Cleared · " + row.Detail
			row.Severity = "Cleared"
		} else {
			row.Severity = string(e.EventSeverity())
		}
	}
	return row
}

func events(ctx context.Context, c *client.Client) reply {
	info, err := c.GetSELInfo(ctx)
	if err != nil {
		return reply{Error: problem(err)}
	}
	r := reply{}
	if info.Entries == 0 {
		return r
	}
	// SEL handles can have gaps. Follow the BMC's next-record pointers,
	// retain the latest 64 entries and bound both time and records read.
	seen := map[uint16]bool{}
	streamCtx, stop := context.WithCancel(ctx)
	defer stop()
	for entry := range c.GetSELEntriesStream(streamCtx, 0) {
		if entry.Err != nil {
			if len(r.Events) == 0 {
				return reply{Error: problem(entry.Err)}
			}
			r.Partial = true
			break
		}
		if len(seen) == 1024 || seen[entry.Ok.RecordID] {
			r.Partial = true
			break
		}
		seen[entry.Ok.RecordID] = true
		if len(r.Events) == 64 {
			r.Events = r.Events[1:]
		}
		r.Events = append(r.Events, event(entry.Ok))
	}
	for i, j := 0, len(r.Events)-1; i < j; i, j = i+1, j-1 {
		r.Events[i], r.Events[j] = r.Events[j], r.Events[i]
	}
	r.Partial = r.Partial || ctx.Err() != nil || len(seen) < int(info.Entries)
	return r
}

func inventory(ctx context.Context, c *client.Client) reply {
	f, err := c.GetFRU(ctx, 0, "Built-in FRU")
	if err != nil {
		return reply{Error: problem(err)}
	}
	r := reply{}
	add := func(k string, v []byte) {
		if value := clean(string(v)); value != "" {
			r.Inventory = append(r.Inventory, field{k, value})
		}
	}
	if p := f.ProductInfoArea; p != nil {
		add("Manufacturer", p.Manufacturer)
		add("Product", p.Name)
		add("Model", p.PartModel)
		add("Version", p.Version)
		add("Serial number", p.SerialNumber)
		add("Asset tag", p.AssetTag)
	}
	if b := f.BoardInfoArea; b != nil {
		add("Board manufacturer", b.Manufacturer)
		add("Board", b.ProductName)
		add("Board serial", b.SerialNumber)
		add("Board part", b.PartNumber)
	}
	if h := f.ChassisInfoArea; h != nil {
		add("Chassis", []byte(h.ChassisType.String()))
		add("Chassis serial", h.SerialNumber)
		add("Chassis part", h.PartNumber)
	}
	if len(r.Inventory) == 0 {
		return reply{Error: "inventory"}
	}
	return r
}

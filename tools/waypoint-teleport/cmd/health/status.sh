export LC_ALL=C
read up rest < /proc/uptime || exit 1
printf 'uptime %s\n' "${up%%.*}"
read load rest < /proc/loadavg && printf 'load %s\n' "$load"
awk '/^MemTotal:/ {t=$2} /^MemAvailable:/ {a=$2} END {if (t && a) print "memory",t,a}' /proc/meminfo
if [ -r /sys/class/thermal/thermal_zone0/temp ]; then
  read temp < /sys/class/thermal/thermal_zone0/temp && printf 'temp %s\n' "$temp"
fi
if read tag usr nice sys idle waitio irq soft steal rest < /proc/stat && [ "$tag" = cpu ]; then
  printf 'cpu %s %s %s %s %s %s %s %s\n' "$usr" "$nice" "$sys" "$idle" "$waitio" "$irq" "$soft" "$steal"
fi

# Cache relatively static inventory for 30 seconds on the persistent USB stream.
if [ -z "${wp_next:-}" ] || [ "${up%%.*}" -ge "$wp_next" ]; then
  wp_next=$((${up%%.*} + 30))
  wp_inventory=$(
    for file in /etc/pineapple/pineapple_version /etc/pineapple/version; do
      if [ -r "$file" ]; then
        awk 'NR==1 && length($1)<=48 && $1 ~ /^[vV]?[0-9][0-9a-zA-Z_.-]*$/ {print "firmware",$1}' "$file"
        break
      fi
    done
    df -k 2>/dev/null | awk '($NF=="/" || $NF=="/overlay" || $NF ~ /^\/(mnt|media)\//) && NF==6 && length($NF)<=48 && ++n<=6 {print "disk",$NF,$2,$3}'
    n=0
    for path in /sys/bus/usb/devices/[0-9]*-*; do
      if [ -r "$path/idVendor" ] && read vendor < "$path/idVendor" && read product < "$path/idProduct"; then
        printf 'usb %s:%s\n' "$vendor" "$product"
        n=$((n+1))
        [ "$n" -lt 8 ] || break
      fi
    done
    ip -4 addr show 2>/dev/null | awk '/^[0-9]+:/ {dev=$2; sub(/[:@].*$/,"",dev)} $1=="inet" && dev!="" && dev!="lo" && ++n<=16 {print "addr",dev,$2}'
    ip -4 route show 2>/dev/null | awk 'NR<=16 {via="-"; dev=""; for(i=2;i<NF;i++){if($i=="via") via=$(i+1); if($i=="dev") dev=$(i+1)} if(dev!="") print "route",$1,via,dev}'
    for file in /tmp/resolv.conf.d/resolv.conf.auto /tmp/resolv.conf.auto /etc/resolv.conf; do
      if [ -r "$file" ]; then
        awk '$1=="nameserver" && length($2)<=45 && ++n<=4 {print "dns",$2}' "$file"
        break
      fi
    done
  )
fi
printf '%s\n' "$wp_inventory"
count=0
for path in /sys/class/net/wlan*; do
  [ -d "$path" ] || continue
  count=$((count+1))
  [ "$count" -le 8 ] || break
  dev=${path##*/}
  state=unknown
  if [ -r "$path/operstate" ]; then read state < "$path/operstate"; fi
  phy=-
  flags=-
  if [ -r "$path/phy80211/index" ]; then read phy < "$path/phy80211/index" || phy=-; fi
  if [ -r "$path/flags" ]; then read flags < "$path/flags" || flags=-; fi
  stats="$path/statistics"
  if [ -r "$stats/rx_errors" ] && read re < "$stats/rx_errors" && read te < "$stats/tx_errors" && read rd < "$stats/rx_dropped" && read td < "$stats/tx_dropped"; then
    printf 'health %s %s %s %s %s %s\n' "$dev" "$state" "$re" "$te" "$rd" "$td"
  else
    printf 'health %s %s\n' "$dev" "$state"
  fi
  printf 'identity %s %s %s\n' "$dev" "$phy" "$flags"
  if [ -r "$stats/rx_bytes" ] && read rb < "$stats/rx_bytes" && read tb < "$stats/tx_bytes" && read rp < "$stats/rx_packets" && read tp < "$stats/tx_packets"; then
    printf 'traffic %s %s %s %s %s\n' "$dev" "$rb" "$tb" "$rp" "$tp"
  fi
  info=$(iw dev "$dev" info 2>/dev/null | awk '$1=="type" {mode=$2} $1=="channel" {channel=$2; freq=$3; gsub(/[^0-9]/,"",freq); for(i=1;i<NF;i++) if($i=="width:") {width=$(i+1);sub(/MHz$/,"",width)}} END {print mode ":" channel ":" (freq?freq:"-") ":" (width?width:"-")}')
  mode=${info%%:*}
  fields=${info#*:}
  channel=${fields%%:*}
  rest=${fields#*:}
  freq=${rest%%:*}
  width=${rest#*:}
  # Query local driver capabilities once per physical radio per inventory cycle.
  if [ -r "$path/phy80211/index" ] && [ "$phy" != "-" ]; then
    case "$phy" in
      *[!0-9]*|'') continue;;
    esac
    if [ -z "${caps_until:-}" ] || [ "${up%%.*}" -ge "$caps_until" ]; then
      caps_until=$((${up%%.*}+30))
      caps_cache=
    fi
    caps=$(printf '%s\n' "$caps_cache" | awk -v p="$phy" '$1==p { $1=""; print; exit }')
    if [ -z "$caps" ]; then
      caps=$(iw phy "phy$phy" info 2>/dev/null | awk '
        $1=="*" && $3=="MHz" {
          if ($2>=2400 && $2<=2500) b=1
          if ($2>=4900 && $2<=5900) a=1
          if ($2>=5925 && $2<=7125) c=1
        }
        /HT20/ { w20=1 }
        /HT20\/HT40/ { w40=1 }
        /VHT Capabilities/ { w80=1 }
        /Supported Channel Width:.*160 MHz/ && !/neither/ { w160=1 }
        END {
          printf "bands %s%s%s- widths %s%s%s%s-", b?"2.4GHz,":"",a?"5GHz,":"",c?"6GHz,":"",w20?"20,":"",w40?"40,":"",w80?"80,":"",w160?"160,":""
        }')
      caps_cache="$caps_cache
$phy $caps"
    fi
    printf 'hardware %s %s' "$dev" "$caps"
    driver=$(readlink "$path/device/driver" 2>/dev/null)
    if [ -n "$driver" ]; then printf ' driver %s' "${driver##*/}"; fi
    if [ -r "$path/device/../idVendor" ] && read vid < "$path/device/../idVendor" && read pid < "$path/device/../idProduct"; then
      printf ' usb %s:%s' "$vid" "$pid"
    fi
    printf ' freq %s current %s\n' "$freq" "$width"
  fi

  if [ -n "$channel" ]; then printf 'channel %s %s\n' "$dev" "$channel"; fi
  case "$mode" in
    managed) ;;
    monitor) printf 'radio %s Monitor\n' "$dev";continue;;
    AP) printf 'radio %s AP\n' "$dev";continue;;
    *) printf 'radio %s Other\n' "$dev";continue;;
  esac
  if ! details=$(iw dev "$dev" link 2>/dev/null); then
    printf 'radio %s Unavailable\n' "$dev"
    continue
  fi
  printf '%s\n' "$details" | awk -v dev="$dev" '
    $1 == "Not" && $2 == "connected." { disconnected=1 }
    $1 == "Connected" && $2 == "to" { connected=1 }
    $1 == "freq:" { freq = $2 }
    $1 == "signal:" { signal = $2 }
    $1 == "tx" && $2 == "bitrate:" { tx = $3 }
    $1 == "rx" && $2 == "bitrate:" { rx = $3 }
    END {
      if (disconnected) print "radio",dev,"Disconnected"
      else if (freq && signal) print dev, freq, signal, tx+0, rx+0
      else if (connected) print "radio",dev,"Associated"
      else print "radio",dev,"Unavailable"
    }'
  unset details
done

#!/usr/bin/env bash
# PipPop'u Xcode ile kendi iPhone'una kurar. Mac'te, Terminal'de çalıştır:
#
#   cd ~/PipPop && git checkout claude/ios-app && git pull
#   ./scripts/ios-xcode.sh          # derle ve bağlı iPhone'a kur
#   ./scripts/ios-xcode.sh open     # Xcode'u aç, oradan ▶ ile kur
#   ./scripts/ios-xcode.sh debug    # test derlemesi: kayıtlar ve Safari Web Denetçisi
#   ./scripts/ios-xcode.sh testflight  # TestFlight'a yüklenecek .ipa (docs/TESTFLIGHT.md)
#
# Eksik araçları (Rust, Node, XcodeGen) kendisi kurar. Xcode'u ve
# Homebrew'u kurmaz: onlar için ne yapacağını yazar ve durur.
# Ayrıntılar: docs/IPHONE-XCODE.md
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$PWD

say()  { printf '\n\033[1m==> %s\033[0m\n' "$1"; }
stop() { printf '\n\033[31m%s\033[0m\n' "$1" >&2; exit 1; }

[ "$(uname)" = Darwin ] || stop "Bu betik yalnızca Mac'te çalışır."

say "1/6 Xcode"
if [ ! -d /Applications/Xcode.app ]; then
  stop "Xcode yok. App Store'dan Xcode'u kur, bir kez aç (ek bileşenleri kurmasına izin ver), sonra bu betiği tekrar çalıştır."
fi
if ! xcrun --sdk iphoneos --show-sdk-path > /dev/null 2>&1; then
  stop "Xcode'un iPhone bileşenleri eksik. Şunu çalıştır, sonra tekrar dene:
  sudo xcode-select -s /Applications/Xcode.app/Contents/Developer && sudo xcodebuild -runFirstLaunch"
fi
echo "Xcode hazır: $(xcodebuild -version | head -1)"

say "2/6 Homebrew, Node, XcodeGen"
if ! command -v brew > /dev/null; then
  stop "Homebrew yok. https://brew.sh adresindeki tek satırlık komutla kur, sonra bu betiği tekrar çalıştır."
fi
command -v node > /dev/null || brew install node
command -v xcodegen > /dev/null || brew install xcodegen
echo "Node $(node --version), XcodeGen $(xcodegen --version 2>/dev/null | tail -1)"

say "3/6 Rust"
if ! command -v cargo > /dev/null && [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi
if ! command -v rustup > /dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi
rustup update stable --no-self-update > /dev/null
rustup target add aarch64-apple-ios > /dev/null
echo "$(rustc --version), iPhone hedefi kurulu"

# The Tauri CLI comes from desktop/package.json (pinned in its lockfile).
# Xcode's "Build Rust Code" step calls it back as `npm run -- tauri ...`,
# so it must be installed there, not run through a one-off npx.
(cd "$ROOT/desktop" && npm ci --no-audit --no-fund --loglevel=error)
TAURI=(npx --no-install tauri)
CONFIG=()
if [ -n "${PIPPOP_BUNDLE_ID:-}" ]; then
  # Apple bu kimliği başka bir hesaba verdiyse kendine ait bir tane seç,
  # örn. PIPPOP_BUNDLE_ID=com.adin.pippop ./scripts/ios-xcode.sh
  CONFIG=(--config "{\"identifier\":\"$PIPPOP_BUNDLE_ID\"}")
fi

say "4/6 İmza (Apple ID / geliştirici üyeliği)"
if [ -z "${APPLE_DEVELOPMENT_TEAM:-}" ]; then
  if ! security find-identity -v -p codesigning 2>/dev/null | grep -q "Apple Development"; then
    stop "Bu Mac'te imza sertifikası yok. Bir kez şunu yap:
  1) Xcode → Settings (⌘,) → Accounts → + → Apple ID ile giriş yap.
  2) Listeden '(Personal Team)' satırını seç → Manage Certificates… → + → Apple Development.
  Sonra bu betiği tekrar çalıştır."
  fi
  # The team id is the certificate's OU field (10 letters/digits). A Mac
  # can hold several (personal team + paid membership): list them all.
  TEAMS=$(security find-certificate -a -c "Apple Development" -p 2>/dev/null |
    awk '/BEGIN CERT/{c=""} {c=c $0 "\n"} /END CERT/{printf "%s", c | "openssl x509 -noout -subject"; close("openssl x509 -noout -subject")}' 2>/dev/null |
    sed -n 's/.*OU *= *\([A-Z0-9]\{10\}\).*/\1/p' | sort -u)
  APPLE_DEVELOPMENT_TEAM=$(echo "$TEAMS" | head -1)
  if [ "$(echo "$TEAMS" | grep -c .)" -gt 1 ]; then
    echo "Bu Mac'te birden çok ekip var: $(echo "$TEAMS" | tr '\n' ' ')"
    echo "İlki kullanılıyor. Başkasını seçmek için: APPLE_DEVELOPMENT_TEAM=XXXXXXXXXX ./scripts/ios-xcode.sh"
  fi
fi
if [ -z "$APPLE_DEVELOPMENT_TEAM" ]; then
  stop "Ekip numarası (Team ID) bulunamadı. Xcode → Settings → Accounts → Apple ID'ni seç;
  '(Personal Team)' yanındaki 10 karakterlik kodu kullanarak tekrar çalıştır:
  APPLE_DEVELOPMENT_TEAM=XXXXXXXXXX ./scripts/ios-xcode.sh"
fi
export APPLE_DEVELOPMENT_TEAM
echo "Ekip (Team ID): $APPLE_DEVELOPMENT_TEAM"

say "5/6 Xcode projesi"
cd "$ROOT/desktop"
# A project generated without (or with another) team cannot sign: make it again.
if [ -d gen/apple ] && ! grep -rqs "DEVELOPMENT_TEAM = $APPLE_DEVELOPMENT_TEAM" gen/apple/*.xcodeproj/project.pbxproj; then
  rm -rf gen/apple
fi
if [ ! -d gen/apple ]; then
  "${TAURI[@]}" ios init ${CONFIG[@]+"${CONFIG[@]}"}
fi
# iPhone only (no iPad build, so the App Store asks for no iPad screenshots).
# Every run, so an older generated project is fixed too.
sed -i '' 's/TARGETED_DEVICE_FAMILY = "1,2";/TARGETED_DEVICE_FAMILY = 1;/' gen/apple/*.xcodeproj/project.pbxproj
grep -q "TARGETED_DEVICE_FAMILY" gen/apple/project.yml ||
  sed -i '' 's/^\( *\)ENABLE_BITCODE:\(.*\)$/\1ENABLE_BITCODE:\2\
\1TARGETED_DEVICE_FAMILY: 1/' gen/apple/project.yml
grep -q "TARGETED_DEVICE_FAMILY = 1;" gen/apple/*.xcodeproj/project.pbxproj ||
  echo "UYARI: Uygulama sadece iPhone'a ayarlanamadı (iPad de açık kalabilir); bu satırı bana gönder."
icons=$(find gen/apple -type d -name AppIcon.appiconset | head -1)
[ -n "$icons" ] && cp icons/ios/*.png "$icons/"
echo "Proje: desktop/gen/apple"

say "6/6 Derle ve iPhone'a kur"
echo "Sürüm: $(git -C "$ROOT" log -1 --format='%h %s')"
[ "${1:-}" = testflight ] || echo "iPhone kabloyla bağlı ve kilidi açık olsun. İlk seferde telefonda 'Bu bilgisayara güven' de."
if [ "${1:-}" = testflight ]; then
  # An App Store–signed .ipa for TestFlight. Needs the paid Apple Developer
  # team (APPLE_DEVELOPMENT_TEAM) and the app created in App Store Connect.
  # Every upload needs a higher build number: the date and time give one.
  build=$(date +%y%m%d%H%M)
  echo "TestFlight paketi, yapı numarası $build"
  rm -rf gen/apple/build
  "${TAURI[@]}" ios build --export-method app-store-connect --build-number "$build" ${CONFIG[@]+"${CONFIG[@]}"}
  ipa=$(find gen/apple/build -name "*.ipa" | head -1)
  [ -n "$ipa" ] || stop "Paket (.ipa) oluşmadı; yukarıdaki hatayı bana gönder."
  version=$(node -p "require('./tauri.conf.json').version")
  out="$HOME/Desktop/PipPop_${version}_${build}_TestFlight.ipa"
  cp "$ipa" "$out"
  echo
  echo "Hazır: $out"
  # Optional, fully automatic upload with an App Store Connect API key
  # (docs/TESTFLIGHT.md → "Otomatik yükleme"); the key file stays on this Mac.
  if [ -n "${ASC_KEY_ID:-}" ] && [ -n "${ASC_ISSUER_ID:-}" ]; then
    say "App Store Connect'e yükleniyor"
    xcrun altool --upload-app -f "$out" -t ios --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID" ||
      stop "Yükleme olmadı. Dosyayı Transporter ile yükleyebilirsin: $out"
    echo "Yüklendi. 10-30 dakika içinde App Store Connect → PipPop → TestFlight'ta görünür."
    exit 0
  fi
  # Otherwise hand the file to Transporter: only "Deliver" is left to press.
  if [ -d /Applications/Transporter.app ]; then
    open -a Transporter "$out"
    echo "Transporter açıldı. Apple ID ile giriş yap (ilk seferde), dosyanın yanındaki 'Teslim Et' (Deliver) düğmesine bas."
  else
    echo "Transporter kurulu değil: App Store açılıyor, 'Al' de, sonra bu komutu tekrar çalıştır"
    echo "ya da Transporter'ı açıp bu dosyayı pencereye sürükle."
    open "macappstore://apps.apple.com/app/transporter/id1450874784" || true
  fi
  exit 0
fi
if [ "${1:-}" = debug ]; then
  echo "Test derlemesi: uygulamanın kayıtları bu pencerede akar."
  echo "Sayfa hatalarını görmek için: iPhone Ayarlar → Uygulamalar → Safari → İleri Düzey → Web Denetçisi açık;"
  echo "Mac'te Safari → Ayarlar → İleri Düzey → 'Web geliştiricileri için özellikleri göster';"
  echo "sonra Safari menüsü Geliştir → (iPhone'un) → PipPop → Konsol."
  "${TAURI[@]}" ios run --no-watch ${CONFIG[@]+"${CONFIG[@]}"}
elif [ "${1:-}" = open ]; then
  echo "Xcode açılıyor. Üstten iPhone'unu seç, ▶ (Run) düğmesine bas."
  echo "Xcode derlerken bu pencere açık kalmalı; bitince Ctrl+C."
  "${TAURI[@]}" ios run --release --open ${CONFIG[@]+"${CONFIG[@]}"}
else
  "${TAURI[@]}" ios run --release --no-watch ${CONFIG[@]+"${CONFIG[@]}"}
fi

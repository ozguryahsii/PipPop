# PipPop'u Xcode ile kendi iPhone'una kurmak

Bunun için bir **Mac**, **Xcode** ve ücretsiz bir **Apple ID** yeter. Ücretli
geliştirici hesabı gerekmez. Ücretsiz hesapla kurulan uygulama **7 gün**
çalışır; sonra aynı komutla yeniden kurarsın, veriler silinmez.
**Ücretli Apple Developer üyeliğin varsa** aynı adımlar geçerli; Xcode'da o
hesapla giriş yaptığında uygulama 1 yıl çalışır. Mac'te birden çok ekip
varsa betik hepsini listeler, istediğini `APPLE_DEVELOPMENT_TEAM=...` ile seçersin.

## Bir kerelik hazırlık

1. **Xcode:** App Store'dan kur ve bir kez aç. Ek bileşenleri kurmak isterse
   izin ver.
2. **Homebrew:** https://brew.sh adresindeki tek satırlık komutu Terminal'e
   yapıştır.
3. **Apple ID'yi Xcode'a ekle:**
   Xcode → *Settings* (⌘,) → *Accounts* → **+** → *Apple ID* ile giriş yap.
   Sonra listeden **(Personal Team)** satırını seç → *Manage Certificates…*
   → **+** → *Apple Development*.
4. **iPhone'da Geliştirici Modu** (iOS 16 ve sonrası):
   *Ayarlar → Gizlilik ve Güvenlik → Geliştirici Modu* → aç. Telefon yeniden
   başlar, açılınca "Aç" de. (Bu seçenek, telefonu bir kez Mac'e bağlayıp
   Xcode açıkken görünür.)

## Kurulum

iPhone'u kabloyla Mac'e bağla, kilidini aç. İlk seferde telefonda **"Bu
bilgisayara güven"** de. Sonra Terminal'de:

```bash
cd ~/PipPop
git fetch origin
git checkout claude/ios-app
git pull
./scripts/ios-xcode.sh
```

Betik eksik araçları (Rust, Node, XcodeGen) kendisi kurar, Xcode projesini
hazırlar, uygulamayı derler ve bağlı iPhone'a kurar. Birden fazla cihaz
varsa hangisine kurulacağını sorar. İlk derleme 10–20 dakika sürebilir.

**İlk açılışta** iPhone "Güvenilmeyen Geliştirici" derse:
*Ayarlar → Genel → VPN ve Cihaz Yönetimi* → kendi Apple ID'n → **Güven**.

### Xcode penceresinden kurmak istersen

```bash
./scripts/ios-xcode.sh open
```

Xcode açılır. Üstteki cihaz menüsünden iPhone'unu seç, **▶ (Run)** düğmesine
bas. Xcode derlerken Terminal penceresi açık kalmalı. İş bitince Terminal'de
Ctrl+C.

Xcode imza hatası verirse: soldan projeyi seç → *Signing & Capabilities* →
*Team* olarak **(Personal Team)** seç.

## Sık karşılaşılan hatalar

| Hata | Çözüm |
|---|---|
| "Bu Mac'te imza sertifikası yok" | Yukarıdaki 3. adımı yap. |
| `Signing … requires a development team` | Betik ekip numarasını sertifikadan kendisi bulur. Bulamazsa: Xcode → Settings → Accounts → Apple ID → *(Personal Team)* yanındaki 10 karakterlik kodla çalıştır: `APPLE_DEVELOPMENT_TEAM=XXXXXXXXXX ./scripts/ios-xcode.sh` |
| `npm error enoent Could not read package.json` (Build Rust Code) | Eski betik sürümü. `git pull` yap ve betiği tekrar çalıştır; Tauri aracı artık `desktop/package.json` ile kuruluyor. |
| `Failed to register bundle identifier` / "kimlik kullanılamıyor" | Bu uygulama kimliğini başka bir hesap almış. Kendine ait bir kimlikle kur: `PIPPOP_BUNDLE_ID=com.seninadin.pippop ./scripts/ios-xcode.sh` |
| "Developer Mode disabled" | Yukarıdaki 4. adımı yap. |
| "Could not launch… Untrusted Developer" | *Ayarlar → Genel → VPN ve Cihaz Yönetimi* → **Güven**. |
| 7 gün sonra uygulama açılmıyor | Ücretsiz Apple ID'nin süresi doldu (ücretli geliştirici üyeliğinde süre 1 yıldır). `./scripts/ios-xcode.sh` ile yeniden kur; veriler kalır. |
| "xcodebuild -runFirstLaunch" uyarısı | Betiğin yazdığı `sudo …` komutunu çalıştır, sonra tekrar dene. |

## iPhone'da bilmen gerekenler

- Uygulama **ekrandayken** çalışır. iOS, arka plandaki uygulamaların ağ
  bağlantısını kısa sürede durdurur; PipPop'a dönünce yeniden bağlanır.
- Tor köprüleri iPhone'da yok (iOS yardımcı program çalıştırmaya izin vermez).
- Kaydettiğin dosyalar: *Dosyalar → iPhone'umda → PipPop*.

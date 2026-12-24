# PipPop – Secure Messenger

<img src="branding/logo.svg" width="96" alt="PipPop logosu">

Tamamen anonim, sunucusuz, uçtan uca şifreli mesajlaşma. Mesajlar cihazdan
cihaza zıplayarak yerel ağ (Wi-Fi/kablo) ve **Tor** üzerinden iletilir.

- **Hiçbir bilgi istenmez.** Hesap = cihazda üretilen anahtarlar. Telefon,
  e-posta, isim yok.
- **Hiç sunucu yok.** Kişi ekleme yalnızca QR kodu veya kart metnini
  kopyala-yapıştır ile yapılır. Kullanıcı dizini yoktur.
- **Aracılar hiçbir şey göremez.** Mesajı taşıyan cihazlar içeriği,
  göndereni ve alıcıyı göremez.
- **Kuantum sonrası koruma.** Mesh zarfı X-Wing (ML-KEM-768 + X25519) ile
  mühürlenir.
- **Kaybolan mesajlar.** Her sohbet penceresinde süre seçilir (30 sn – 4 hafta).
- **Açık kaynak:** GPL-3.0-or-later.

## Kurulum (test sürümü)

Kurulum dosyaları GitHub Actions'ta otomatik üretilir (`installers`
iş akışı → *Artifacts*).

**Windows (.msi):** Dosya henüz kod-imzalı değil. "Windows bilgisayarınızı
korudu" uyarısında **Ek bilgi → Yine de çalıştır** deyin. İlk açılışta
Windows Güvenlik Duvarı izin isterse **Özel ağlar**a izin verin (aynı
ağdaki arkadaşlarınızı bulmak için gerekli).

**macOS (.dmg, Apple Silicon + Intel):** Uygulamayı Applications'a sürükleyin.
Apple'a kayıtlı imza olmadığı için ilk açılışta **sağ tık → Aç** deyin
(veya Sistem Ayarları → Gizlilik ve Güvenlik → *Yine de Aç*). "Yerel ağdaki
cihazları bulma" izni sorulursa **İzin Ver** deyin.

macOS bazen indirilen dosyayı "hasarlı" diye gösterir. O durumda Terminal'de:

```bash
xattr -cr /Applications/PipPop.app
```

**İndirdiğin dosyayı kontrol et (SHA-256):** Her paketin içinde
`SHA256SUMS.txt` var; aynı değer iş akışı sayfasının özetinde de yazar.
Kendi hesapladığın değer bununla birebir aynı olmalı, değilse kurma.

```bash
# macOS (Terminal)
shasum -a 256 PipPop_0.7.1_universal.dmg
```

```powershell
# Windows (PowerShell)
Get-FileHash .\PipPop_0.7.1_x64_en-US.msi -Algorithm SHA256
# ya da Komut İstemi: certutil -hashfile PipPop_0.7.1_x64_en-US.msi SHA256
```

### iPhone (.ipa, deneme)

iPhone sürümü GitHub Actions'ta `ios` iş akışında üretilir
(`PipPop-<sürüm>-ios-ipa`). Dosya **imzasızdır**: Apple, App Store dışından
gelen uygulamayı ancak bir Apple kimliğiyle imzalanınca kurar. Ücretsiz yol:

1. Bilgisayara (Windows veya Mac) **Sideloadly**'yi kur (sideloadly.io).
   iPhone'u kabloyla bağla.
2. `.ipa` dosyasını Sideloadly'ye sürükle, **Apple ID**'ni yaz, *Start*.
   Normal (ücretsiz) bir Apple ID yeter; mümkünse sadece bunun için yeni
   bir Apple ID aç.
3. iPhone'da: **Ayarlar → Genel → VPN ve Cihaz Yönetimi** → kendi Apple
   ID'ne *Güven*. iOS 16 ve sonrası: **Ayarlar → Gizlilik ve Güvenlik →
   Geliştirici Modu**'nu aç (telefon yeniden başlar).
4. Ücretsiz Apple ID ile imza **7 gün** geçerli; sonra Sideloadly ile
   tekrar yükle (veriler kalır).

iPhone'da bilmen gerekenler:

- **Uygulama açıkken çalışır.** iOS, arka plandaki uygulamaların ağ
  bağlantısını birkaç saniye içinde durdurur; PipPop'a dönünce yeniden
  bağlanır ve bekleyen mesajlar gelir. Bildirimler uygulama açıkken ya da
  yeni arka plana alınmışken gelir; sunucu olmadığı için uygulama
  kapalıyken bildirim gelemez.
- **Tor köprüleri yok:** iOS, köprü yardımcı programının çalışmasına izin
  vermez. Tor engelli ağlarda iPhone'dan bağlanılamayabilir.
- **Yerel ağ sınırlı:** iOS, Apple'dan özel izin almamış uygulamaların ağa
  yayın (beacon) göndermesini engeller. Aynı Wi-Fi'deki PipPop'lar iPhone'u
  kendiliğinden bulamayabilir; Tor ile konuşma her zaman çalışır.
- Kaydettiğin dosyalar ve yedekler **Dosyalar → iPhone'umda → PipPop**
  klasörüne gider.
- Ekran görüntüsü engeli: Ayarlar → Kilit → *Ekran görüntüsünü engelle*
  (varsayılan açık); ekran kaydı ve yansıtma sırasında içerik gizlenir.

**Arkadaşlara dağıtmak (TestFlight):** [docs/TESTFLIGHT.md](docs/TESTFLIGHT.md).

**Mac'in varsa (önerilen):** Xcode ile doğrudan kendi iPhone'una kur, tek
komutla: [docs/IPHONE-XCODE.md](docs/IPHONE-XCODE.md).

### İki kişiyle deneme

1. İki bilgisayara kurun, ikisinde de parola belirleyip hesap açın.
2. Birinde token'a (sol üst) tıklayın → **Kartımı kopyala**. Kartı diğer
   kişiye herhangi bir yoldan gönderin.
3. Diğerinde **+ Kişi ekle** → kartı yapıştırın → **Ekle**. İstek hemen
   gider; mesaj yazmanız gerekmez.
4. İlk bilgisayarda **Seni kişilerine eklemek istiyor** çıkar → **Kabul et**
   (ya da **Reddet**). Görünmez moddayken istek gitmez; ilk mesajınızla
   gider.

- Aynı Wi-Fi'deyseniz sol üstte **Yerel ağ: 1** görünür ve mesajlar anında
  gider.
- Farklı yerlerdeyseniz **Tor** kullanılır. Tor ilk açılışta 1–3 dakikada
  hazır olur. Kartınıza Tor adresiniz eklenir ve kişilerinize otomatik
  iletilir. Bu yüzden ilk tanışmayı Tor hazır olduktan sonra yapmak en
  kolayıdır. Tor'da mesajlar birkaç saniye gecikebilir.

### Tor engelliyse (WebTunnel köprüsü)

Bazı ağlarda (Türkiye'deki birçok internet sağlayıcısı, şirket ağları) Tor'a
doğrudan bağlantı engellenir. Bu durumda sol üstte kırmızı **Tor: engelli ⚠**
görünür. Ona tıklayıp **Tor köprüleri** alanına bir WebTunnel köprüsü
yapıştırın:

1. https://bridges.torproject.org adresine girin, köprü türü olarak
   **webtunnel** seçin (ya da Telegram'da `@GetBridgesBot`).
2. Gelen satırı (`webtunnel [....]:443 ... url=https://... ver=0.0.1`)
   olduğu gibi yapıştırıp **Kaydet**'e basın. Yeniden başlatmaya gerek yok.

WebTunnel, Tor trafiğini sıradan bir HTTPS web sitesi ziyareti gibi
gösterir. Güvenlik değişmez: köprü sadece Tor'a giriş kapısıdır, mesajları
ve kiminle konuştuğunuzu göremez (IP adresinizi görür, tıpkı normal Tor'daki
ilk düğüm gibi). obfs4 köprüleri de desteklenir. Köprü desteğini Tor
Projesi'nin resmi `lyrebird` yardımcı programı sağlar; kurulum dosyasına
gömülüdür.

### Durum: Çevrimiçi / Meşgul / Görünmez

Sol üstteki seçiciden durumunu ayarla (Teams'teki gibi). Kişilerinin
yanında yeşil (çevrimiçi), kırmızı (meşgul) veya gri (çevrimdışı) nokta
görünür. Durum yalnızca **kabul ettiğin** kişilere, şifreli olarak gider;
yabancılar ve aradaki cihazlar göremez.

**Görünmez:** Uygulama kapalıymış gibi davranır: kişilerine hiçbir durum mesajı
gitmez, birkaç dakika içinde seni çevrimdışı görürler ve mesajlarına ✓✓ gitmez.
Mesajları yine alırsın ve yazabilirsin.

### Bilgisayarım bozulursa / format atarsam?

Sunucu olmadığı için verilerin yalnızca senin cihazında durur. Kaybetmemek
için iki yol var (**Ayarlar → Hesap ve güvenlik**):

| | Ne geri gelir? | Nasıl? |
|---|---|---|
| **Şifreli yedek** (`.pipbackup` dosyası) | Her şey: kişiler, gruplar, mesajlar, fotoğraflar, aynı token ve Tor adresi | Dosyayı USB'ye vb. kaydet. Ayrı bir **yedek parolası** ile şifrelenir. Yeni kurulumda açılış ekranında **Yedekten geri yükle**. |
| **24 kurtarma kelimesi** | Kimliğin: aynı token ve aynı Tor adresi | Kâğıda yaz. Yeni kurulumda **Kurtarma kelimeleriyle geri yükle**. Kişilerini kartlarıyla yeniden eklemen gerekir (seni tanımaya devam ederler, yeni istek görmezler). |

Yedeği geri yükleyince şifreli oturumlar kendiliğinden yenilenir: kişilerin
ve grupların ek bir şey yapmaz. Yedekten **sonra** gelen mesajlar geri
gelmez.

Kurtarma kelimelerini bilen herkes senin yerine geçebilir. Fotoğrafını
çekme, kimseyle paylaşma.

### Her şeyi sil ve panik parolası

- **Her şeyi sil:** Hesap parolanı sorar, bu cihazdaki tüm PipPop
  verilerini siler ve uygulamayı yeniden başlatır.
- **Panik parolası:** Ayarlardan belirlenir, hesap parolasından farklı
  olmalı. Açılışta parola yerine panik parolası yazılırsa PipPop **hiçbir
  şey söylemeden** her şeyi siler ve bu parolayla boş, yeni bir hesap açar.
  Uygulama hiç kullanılmamış gibi görünür. Panik parolası ayarlı olsa da
  olmasa da dosyalar ve açılış süresi aynıdır; ayarlandığı dışarıdan
  anlaşılmaz.

Kişilerin seni hâlâ ekli görür ama mesajları sana ulaşmaz. Yedeğin veya
kurtarma kelimelerin varsa geri dönebilirsin.

### Parola ve kilit

- **Güçlü parola zorunlu:** En az 12 karakter ve tahmin edilmesi zor olmalı
  (zxcvbn ile ölçülür, altında zayıf/orta/güçlü çubuğu). Hesap, yedek ve
  panik parolası için geçerli. Birbiriyle ilgisiz birkaç kelime en kolay
  yoldur: `mavi kedi bulut çay`.
- **Yanlış parolada bekleme:** 3 yanlışta 5 dakika, 6'da 30 dakika, 9'da 2
  saat, 12 ve sonrasında her yanlışta 24 saat. Bu yalnızca uygulamanın kendi
  kilit ekranını korur; şifreli dosyaları kopyalayıp başka yerde deneyen
  birine karşı tek koruma güçlü parola ve Argon2'nin her denemeyi
  yavaşlatmasıdır.
- **X yanlış parolada her şeyi sil** (Ayarlar → Kilit; varsayılan kapalı;
  5 / 10 / 20). Geri dönüşü yoktur.
- **Otomatik kilit** (varsayılan 5 dakika; 15 dk, 1 saat, kapalı). Bu bir
  *ekran kilidi*dir: anahtarlar bellekte kalır, mesajlar arka planda gelmeye
  ve başkalarının mesajları taşınmaya devam eder, ama pencere hiçbir şey
  göstermez ve parola girilmeden komut kabul etmez. 🔒 **Kilitle** ise tam
  kilittir: ağ durur, anahtarlar bellekten silinir.
- **Ekran görüntüsü / kaydı / paylaşımı engeli:** Windows'ta
  `WDA_EXCLUDEFROMCAPTURE`, macOS'ta `NSWindowSharingNone`. Çoğu araçta pencere
  siyah/boş görünür, ama macOS 15 ve sonrasındaki bazı kayıt araçları bunu
  yok sayabilir; telefonla ekran fotoğrafını hiçbir şey engelleyemez.
  iPhone'da bunun için resmî bir ayar yok; PipPop, WhatsApp ve Instagram'ın
  tek gösterimlik medyada kullandığı yolu kullanır (iOS'un ekran görüntüsünde
  boş bıraktığı parola alanı katmanı). Apple bunu belgelemediği için uygulama
  dokunmaların hâlâ çalıştığını denetler; art arda üç açılışta hiç dokunma
  gelmezse o iPhone'da engeli kapatır (yoksa uygulama kullanılamaz olurdu) ve
  Ayarlar → Gizlilik'te bunu yazar. Ekran kaydı, AirPlay
  ya da yansıtma sırasında içerik ayrıca gizlenir. 0.7.0'dan beri bu engelin
  **kapatma düğmesi yoktur**. Tek istisna: hesap açılınca kurtarma
  kelimelerinin ilk gösterildiği ekranda ekran görüntüsü alınabilir (ekranda
  uyarı var; fotoğraflar buluta yedekleniyorsa ekran görüntüsü de gider).
- **Arka planda gizle:** Başka pencereye geçince ya da uygulamadan çıkınca
  içerik bulanıklaşır; uygulama değiştiricideki önizlemede de okunmaz
  (iPhone'da bulanıklığı 0.7.1'den beri sistemin kendisi koyar). Her zaman
  açıktır, düğmesi yoktur.

### Bildirimler

Ayarlar → Gizlilik → **Bildirimler**: *Yalnızca "Yeni mesaj"* (varsayılan),
*Gönderenin adıyla* ya da *Kapalı*. Mesajın kendisi bildirimde hiçbir zaman
görünmez; bildirimler kilit ekranında da okunabilir. Pencere öndeyken
bildirim gösterilmez.

### Sohbet menüsü ve arşiv

Listede bir sohbete **basılı tut** (bilgisayarda **sağ tıkla**): *Arşivle*,
*Sessize al*, *Okunmadı / Okundu olarak işaretle*, *Sohbeti sil*. Okunmamış
mesaj sayısı listede görünür.

- **Arşiv:** Arşivlenen sohbet listeden kalkar, Ayarlar → Gizlilik →
  **Arşivlenmiş sohbetler** altında durur ve oradan geri taşınır. Arşivdeki
  sohbetlere mesaj gelmeye devam eder ama **hiçbir zaman bildirim gelmez**;
  yeni mesaj gelince de arşivde kalır.
- **Sessize al:** O sohbetten bildirim gelmez.
- **Sohbeti sil:** Mesajlar yalnızca bu cihazdan silinir; kişi listede kalır.
  Karşı taraftaki mesajlar silinmez (sunucu yok).

Arşiv, sessiz ve okundu bilgisi de şifreli kasada tutulur.

### Fotoğraf, tek gösterimlik fotoğraf ve sesli mesaj

- **Ataç:** *Galeriden fotoğraf*, *Kamerayla çek* (telefonda), *Dosya* ya da
  *Tek gösterimlik fotoğraf*. Fotoğrafların konum ve kamera bilgileri (EXIF)
  gönderilmeden silinir.
- **Tek gösterimlik fotoğraf:** Sohbette önizlemesi yoktur. Alan kişi bir kez
  açar, 10 saniye görünür; açıldığı anda dosyası silinir ve gönderene
  "açıldı" bilgisi gider. Gönderen kendi fotoğrafını saklamaz, açamaz;
  kaydedilemez, yedeğe girmez. Açılmayan tek gösterimlik fotoğraf en geç 2
  haftada silinir. Ekran görüntüsü engellidir, ama karşı taraf ekranı başka
  bir telefonla fotoğraflayabilir.
- **Sesli mesaj** (🎙): Kayıt düğmesine basınca başlar, *Gönder* ya da
  *İptal* ile biter (en fazla 5 dakika). Ayarlar → Gizlilik → **Sesimi gizle**
  (varsayılan açık): ses, cihazdan çıkmadan **robot sesine** çevrilir. Gerçek
  ses tonu ve vurgu yerine tek düze yapay bir ses gelir, gırtlak yapısı her
  kayıtta rastgele kaydırılır; söylenenler anlaşılır ama ses tanınmaz.
  Kesin garanti değildir: kelime seçimi, şive ve konuşma hızı kalır. Orijinal
  kayıt saklanmaz, gönderilmez.

### Kişi eklerken QR kodu

Profilindeki QR kod, içinde kişi kartın olan bir `pippop://add/…`
bağlantısıdır. Arkadaşın onu **PipPop'ta (Kişi ekle → QR kodu okut)** ya da
**telefonunun normal kamerasıyla** okutabilir; kamera PipPop'u açar ve
"Ekle" demeden önce kartı gösterir. Uzaktaki biri için kartı kopyalayıp
göndermek de çalışır.

### Konum gönderme

Sohbette 📍 düğmesi: o anki konumun cihazın konum servisinden **bir kez**
okunur ve en hassas haliyle (7 ondalık basamak, yaklaşık 1 cm çözünürlük;
gerçek doğruluk cihaza bağlıdır ve kartta ±metre olarak yazar) yalnızca o
sohbete şifreli gönderilir. Takip yok, arka planda okuma yok. Konum, bir
metin mesajı olarak `geo:enlem,boylam;u=doğruluk` biçiminde gider
(RFC 5870); eski PipPop sürümleri bunu düz metin olarak gösterir.
*Haritada aç* koordinatları harita sitesine (Apple Haritalar ya da
OpenStreetMap) gönderir. Linux'ta GeoClue konum servisi gerekir.

### Kişi doğrulama

Kişinin token'ını yüz yüze karşılaştırınca sohbet menüsünden **"doğrulandı"**
olarak işaretle (listede ✓). Token anahtarların parmak izi olduğu için, bir
kişinin anahtarı değişirse (ör. yeniden kurulum, kelimesiz yeni hesap) aynı
kişi olarak değil, **yeni ve doğrulanmamış bir kişi isteği** olarak gelir;
istekte bunun için uyarı gösterilir.

Tek bilgisayarda iki profil denemek için (geliştiriciler):
`PIPPOP_PROFILE=ikinci ./PipPop`

## Durum

| Aşama | Durum |
|---|---|
| Rust çekirdek: kimlik, şifreleme, grup, dosya, kasa, mesh yönlendirme | ✅ |
| Kuantum sonrası zarf (X-Wing), spam koruması (iş kanıtı + hız sınırı) | ✅ |
| Kaybolan mesajlar (sohbet başına süre) | ✅ |
| Masaüstü uygulama (Tauri; Windows .msi, macOS .dmg) | ✅ |
| Yerel ağ taşıma (otomatik keşif) | ✅ |
| Tor taşıma (gömülü Arti, onion servis) | ✅ (gerçek ağda test edilmeli) |
| Tor köprüleri (WebTunnel, obfs4) | ✅ |
| Durum (Çevrimiçi / Meşgul / Görünmez) | ✅ |
| Şifreli yedek, 24 kurtarma kelimesi | ✅ |
| Her şeyi sil, panik parolası | ✅ |
| Güçlü parola, yanlış parolada bekleme/silme, otomatik kilit | ✅ |
| Ekran kaydı engeli, arka planda bulanıklaştırma, kişi doğrulama | ✅ |
| Teslim garantisi (onay gelene kadar tekrar sunma) | ✅ |
| Yeni arayüz, koyu / açık / sistem teması (varsayılan koyu) | ✅ |
| Türkçe / İngilizce arayüz (Ayarlar → Görünüm; ilk açılışta bilgisayarın dili) | ✅ |
| Birden fazla cihaz (aynı hesap) | ⏳ ileride |
| Bluetooth LE mesh | ⏳ (mobil ile birlikte) |
| iOS (iPhone; deneme, imzasız .ipa) | 🧪 `claude/ios-app` dalında |
| Android | ⏳ |
| Bağımsız güvenlik denetimi | ⏳ bkz. [SECURITY.md](SECURITY.md) |

## Mimari

```
┌──────────────────────────────────────────────────────────────┐
│ desktop/  Tauri uygulaması (Windows, macOS, Linux)            │
│   ui/        arayüz (HTML/CSS/JS, sıkı CSP)                   │
│   net/lan    UDP yayın ile keşif + TCP bağlantı               │
│   net/tor    gömülü Arti: kendi onion servisin + kişilere arama│
├──────────────────────────────────────────────────────────────┤
│ core/  (Rust, tüm platformlarda ortak – mobil de bunu kullanacak)│
│   identity   anahtarlar, token kullanıcı adı, kişi kartı      │
│   engine     kişiler, Olm oturumları, gruplar, geçmiş, süreler│
│   protocol   şifreli mesaj formatları                         │
│   envelope   mühürlü mesh paketi (HPKE/X-Wing) + iş kanıtı    │
│   attachment parçalı şifreli dosya aktarımı                   │
│   media      fotoğraf: EXIF/GPS silme, küçültme               │
│   vault      cihazdaki şifreli kasa (Argon2id)                │
│   mesh       sakla-taşı-ilet yönlendirme + hız sınırı         │
└──────────────────────────────────────────────────────────────┘
```

Masaüstü için başta Flutter düşünülmüştü; Tauri seçildi çünkü Rust
çekirdeği doğrudan (köprü katmanı olmadan) kullanıyor, küçük `.msi`/`.dmg`
üretiyor ve ileride Android/iOS'u da destekliyor.

## Kimlik ve token

Hesap oluştururken cihazda rastgele 32 baytlık bir **tohum** üretilir;
bu tohum 24 kurtarma kelimesi olarak gösterilir (BIP-39). Şu anahtarların
hepsi tohumdan HKDF-SHA256 ile türetilir: **Ed25519** imza, **Curve25519**
kimlik, **Curve25519** ön-anahtar, **X-Wing** gelen kutusu anahtarı
(ML-KEM-768 + X25519) ve **Tor onion adresi** anahtarı. Bu yüzden aynı
kelimeler her zaman aynı token'ı ve aynı Tor adresini verir.

**Kişi kartı** (`pippop2.…`) bu açık anahtarları, (varsa) imzalı Tor
adresini ve bir imzayı içerir. Paylaşılan şey budur.

**Token** (`PIP-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`) anahtarların 120 bitlik
parmak izidir. Bir yerde aranmaz; yüz yüze veya telefonda "doğru kişiyi mi
ekledim?" diye karşılaştırmak içindir. Tor adresi değişse de token değişmez.

## Şifreleme

| Ne | Nasıl |
|---|---|
| Birebir mesaj | **Olm**: 3DH + **Double Ratchet**. Her mesaj ayrı anahtarla şifrelenir; ileriye dönük gizlilik ve ele geçirme sonrası iyileşme. |
| Grup mesajı | **Megolm**: üyelerin zincir anahtarları birebir kanallardan dağıtılır, üye çıkınca yenilenir. Üye listesi yönetici tarafından **Ed25519 ile imzalanır**. En fazla 32 üye. |
| Mesh zarfı | **HPKE** (RFC 9180) + **X-Wing** KEM (ML-KEM-768 + X25519, kuantum sonrası), HKDF-SHA256, ChaCha20-Poly1305. Pakette **alıcı ve gönderici alanı yoktur**; içerik sabit boyutlara doldurulur. |
| Fotoğraf/dosya | Rastgele anahtar, **XChaCha20-Poly1305**, 30 KiB parçalar, SHA-256 bütünlük. Fotoğraflar yeniden kodlanır, **EXIF/GPS silinir**. En fazla 25 MB. |
| Cihazdaki veriler | **Argon2id** (64 MiB, 3 tur) + XChaCha20-Poly1305. |
| Yedek dosyası | Aynı yöntem, ayrı yedek parolasıyla. Geri yüklemede tüm Olm oturumları ve grup anahtarları yenilenir (eski anahtarlar tekrar kullanılmaz). |

Olm/Megolm için Matrix'in bağımsız denetimden geçmiş
[vodozemac](https://github.com/matrix-org/vodozemac) kütüphanesi, HPKE için
RustCrypto [`hpke`](https://github.com/rozbb/rust-hpke) kullanılır.

## Spam koruması

- **İş kanıtı:** Her paket, gönderen cihazda küçük bir hesaplama (16–18 bit
  SHA-256) gerektirir. Normal kullanıcı fark etmez; ağı milyonlarca paketle
  doldurmak pahalı hale gelir.
- **Hız sınırı:** Her bağlantıya bir jeton kovası (600 paket ani, 10/sn).
- **Depo payı:** Tek bir bağlantıdan gelen paketler deponun en fazla
  ¼'ünü kaplayabilir.
- **Bağlantı sınırı:** Gelen en fazla 16, giden en fazla 32 bağlantı; yerel ağ
  ve Tor için ayrı el sıkışma kuyrukları; aynı yerel IP'den en fazla 3 bağlantı.
- **Yabancı sınırı:** En fazla 50 açık kişi isteği (en eskisi düşer), kabul
  edilmemiş kişi başına 20 mesaj; cevapsız istekler 30 günde silinir.
- Yabancılardan (kabul edilmemiş kişi) ve özelden yazan grup üyelerinden
  gelen dosyalar indirilmez.

## Kaybolan mesajlar

Sohbet başlığındaki ⏱ menüsünden süre seçilir. Süre iki tarafa da
(gruplarda tüm üyelere) iletilir ve sohbette not olarak görünür. Süresi
dolan mesajlar ve ekleri iki cihazdan da silinir. Not: karşı taraf ekran
görüntüsü alabilir veya değiştirilmiş bir uygulama kullanabilir; bu her
mesajlaşma uygulaması için geçerlidir.

## Mesh nasıl çalışır?

İki cihaz karşılaştığında: **Have** ("bende bunlar var") → **Want** ("şunlar
bende yok") → **Packet**. Taşıyıcılar paketleri 30 gün boyunca (en fazla 64
sıçrama) taşır. **Gönderen** ise kendi mesajını karşı taraftan ✓ gelene
kadar süresiz saklar: süresi dolmadan yeniler ve her karşılaşmada yeniden
sunar. Aynı mesajın yeni kopyası aynı kimliği taşıdığı için alıcıda iki kez
görünmez; zaten almışsa onayı tekrar gönderir. Grupta mesaj, her üye onay
verince "iletildi" olur.

> **Uyumluluk:** 0.2.0'dan itibaren paketler 30 gün yaşar. 0.1.x sürümleri 7
> günden eski paketleri reddeder; herkesin 0.2.0'a güncellemesi gerekir. Simülasyon testinde 40 cihaz bir
parkta dolaşıyor; birbirine hiç yaklaşmayan iki kişi arasında mesaj iletilip
teslim bildirimi geri dönüyor, aradaki cihazlar hiçbir paketi açamıyor.

## Bilinen sınırlar (dürüst liste)

Ayrıntılı tehdit modeli: [SECURITY.md](SECURITY.md).

- **Bağımsız güvenlik denetimi henüz yapılmadı.** Bir iç inceleme yapıldı;
  gerçek bir denetim üçüncü bir firma tarafından yapılmalı.
- Kuantum sonrası koruma dış katmandadır (X-Wing). İçteki Olm/Megolm klasik
  kriptografidir; ileride bir saldırgan hem trafiği kaydedip hem de gelen
  kutusu anahtarını çalarsa koruma klasik seviyeye düşer.
- Kurulum dosyaları kod-imzalı değil (yukarıdaki uyarılar).
- Yerel ağda PipPop çalıştığınız görülebilir (kimliğiniz değil). Güvenmediğiniz
  ağlarda Ayarlar → Ağ → Yerel ağ'ı kapatın.
- Bluetooth ve Android uygulaması henüz yok; iPhone sürümü deneme aşamasında.
- Aynı hesap aynı anda yalnızca bir cihazda kullanılmalı. Yedeği ikinci
  bir cihaza yükleyip ikisini birden kullanmak mesajların bölünmesine yol
  açar.
- Silme işlemi dosyaların üstüne rastgele veri yazar, ama SSD'ler ve
  işletim sistemi (takas dosyası, yedekleme) eski kopyalar tutabilir.
  Adli incelemeye karşı tam disk şifrelemesi (BitLocker / FileVault)
  kullanın.

## Sürümler

Her sürüm git'te `vX.Y.Z` etiketiyle işaretlenir (`git tag`). Kurulum
dosyalarının ve indirilen paketlerin adında sürüm yazar
(ör. `PipPop-0.7.1-windows-msi` → `PipPop_0.7.1_x64_en-US.msi`). Uygulama
içinde sürüm, kilit ekranının altında ve Ayarlar → Hakkında'da görünür.

Apple TestFlight'ta her yeni sürüm numarası yeniden incelemeye girer; aynı
numaranın sonraki yapıları incelemesiz geçer. Bu yüzden iPhone testleri
sürerken sürüm numarası sabit tutulur:

- **iPhone:** sürüm aynı kalır, yapı numarası her yüklemede tarih-saatten
  gelir (ör. `0.7.1.2612091035`).
- **Bilgisayar:** `desktop/BUILD` dosyasındaki yapı numarası artırılır;
  2'den itibaren adda yazar (`PipPop_0.7.1-b2_x64_en-US.msi`, uygulamada
  "Sürüm 0.7.1-b2"), git etiketi `v0.7.1-b2` olur.

| Sürüm | Öne çıkanlar |
|---|---|
| 0.7.1 | iPhone düzeltmeleri: ekran görüntüsü engeli gerçekten açık (0.6'dan kalan "kapalı" ayarı siliniyor), uygulama değiştiricide sistemin bulanıklığı, QR okurken "Vazgeç" düğmesi, basılı tutunca menü yazısı seçilmiyor |
| 0.7.0 | Sohbet menüsü (arşiv, sessize al, okunmadı, sil), tek gösterimlik fotoğraf, sesli mesaj ve robot sesi, galeri/kamera, uygulama içi QR okuma ve `pippop://` bağlantısı, ekran görüntüsü engeli ve bulanıklaştırma her zaman açık, klavye düzeltmeleri (telefonda Enter alt satır) |
| 0.6.0 | Bildirimler (mesaj içeriği gösterilmez), konum gönderme, iPhone sürümü (deneme; ekran görüntüsü engeli, TestFlight) |
| 0.5.1 | Güvenlik güncellemesi: serde_json 1.0.157 (RUSTSEC-2026-0649, -0650); bilinen açık varsa kurulum dosyası üretilmez |
| 0.5.0 | Güvenlik düzeltmeleri: silinen mesaj geri gelmez, yabancı istek/mesaj sınırları, ağ saldırılarına dayanıklılık, köprüler şifreli, kurulum dosyası parmak izleri ([SECURITY.md](SECURITY.md) #16–27) |
| 0.4.0 | Türkçe / İngilizce dil seçeneği; durum (renkli nokta), yerel ağ ve Tor ana ekranda aramanın üstünde |
| 0.3.0 | Yeni arayüz (koyu/açık tema, ayrı Ayarlar ekranı) |
| 0.2.0 | Güçlü parola, yanlış parolada bekleme/silme, otomatik kilit, ekran kaydı engeli, kişi doğrulama, teslim garantisi |

Arayüzdeki yazı tipleri (Bodoni Moda, Hanken Grotesk, IBM Plex Mono; SIL Open
Font License) ve simgeler (Lucide; ISC) uygulamanın içinde gelir, internetten
yüklenmez.

## Geliştirme

```bash
cargo test --workspace                        # tüm testler
cargo test -p pippop-core --release \
  --test mesh_simulation -- --nocapture       # kalabalık simülasyonu
cd desktop && cargo tauri dev                 # masaüstü uygulamayı çalıştır
```

Linux'ta masaüstü derlemesi için `libwebkit2gtk-4.1-dev` gerekir.

## Lisans

GPL-3.0-or-later. Bkz. [LICENSE](LICENSE).

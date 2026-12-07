# PipPop'u TestFlight ile arkadaşlara dağıtmak

TestFlight, Apple'ın deneme dağıtımıdır: arkadaşların App Store'daki
**TestFlight** uygulamasıyla PipPop'u kurar, her yeni sürümü oradan alır.
Kurulan deneme sürümü 90 gün çalışır.

Bunun için **ücretli Apple Developer üyeliği** gerekir (ücretsiz Apple ID ile
olmaz). Aşağıdaki adımlar Mac'te yapılır; bilgilerini kimseyle paylaşman
gerekmez.

## 1. Paketi oluştur (betik yapar)

Önce ücretli ekibinin kodunu (Team ID) bul: Xcode → Settings (⌘,) →
Accounts → Apple ID'ni seç → sağda **"(Personal Team)" olmayan** satır. Kod
developer.apple.com → Account → Membership details'ta da yazar.

```
cd ~/PipPop
git pull
APPLE_DEVELOPMENT_TEAM=<ücretli ekibin kodu> ./scripts/ios-xcode.sh testflight
```

Betik:
- App Store için imzalı paketi oluşturur; dağıtım sertifikasını ve
  `app.pippop.messenger` kimliğini Xcode senin hesabında kendisi oluşturur,
- her pakete tarih-saatten yeni bir yapı numarası verir (Apple aynı
  numarayı ikinci kez kabul etmez),
- paketi Masaüstü'ne `PipPop_<sürüm>_<yapı>_TestFlight.ipa` olarak koyar
  ve **Transporter**'ı açar (kurulu değilse App Store sayfasını açar).

"app.pippop.messenger is not available" gibi bir hata çıkarsa bu kimlik
başka bir ekipte (örn. ücretsiz "Personal Team" denemelerinde) kayıtlıdır:
komutun başına kendine ait bir kimlik ekle, örn.
`PIPPOP_BUNDLE_ID=com.adin.pippop`.

## 2. Bir kerelik: App Store Connect'te uygulama kaydı

[App Store Connect](https://appstoreconnect.apple.com) → Apps → **+** →
New App:
- Platform: **iOS**, Name: **PipPop** (alınmışsa "PipPop Messenger" gibi),
- Primary language: **Turkish**,
- Bundle ID: listeden **app.pippop.messenger** (1. adımdan sonra listede çıkar),
- SKU: `pippop` (yalnızca sana görünür), User Access: Full Access.

## 3. Yükle

Transporter'da (ilk seferde Apple ID ile giriş yap) dosyanın yanındaki
**Teslim Et** (Deliver) düğmesine bas. 10-30 dakika içinde App Store Connect
→ PipPop → TestFlight'ta görünür.

**Otomatik yükleme (isteğe bağlı):** App Store Connect → Users and Access →
Integrations → App Store Connect API → **+** (Access: Developer) ile bir
anahtar oluştur, `.p8` dosyasını indir ve
`~/.appstoreconnect/private_keys/` klasörüne koy (dosya Mac'inde kalır,
kimseyle paylaşma). Sonra:

```
ASC_KEY_ID=<Key ID> ASC_ISSUER_ID=<Issuer ID> APPLE_DEVELOPMENT_TEAM=<kod> ./scripts/ios-xcode.sh testflight
```

betik paketi kendisi yükler.

## 4. İlk yüklemede sorulanlar

- **Şifreleme (Export Compliance):** PipPop uçtan uca şifreleme kullanır
  ve bunu Apple'ın hazır şifrelemesi yerine kendi içinde, standart
  algoritmalarla yapar (X25519, Ed25519, ML-KEM, AES-256, ChaCha20-Poly1305,
  SHA-256, Argon2; ayrıca
  Tor). Soruları buna göre doğru yanıtla. Hangi muafiyetin geçerli
  olduğu ve yıllık bildirim gerekip gerekmediği hukuki bir konudur:
  emin değilsen Apple'ın "Export compliance" sayfasına bak ya da bir
  danışmana sor. Doğru yanıtlanmadan test kullanıcıları kurulum yapamaz.
- **Test bilgileri:** TestFlight → Test Information: kısa açıklama, geri
  bildirim e-postası. Gizlilik politikası adresi olarak
  `https://github.com/ozguryahsii/pippop/blob/claude/epic-gates-oywy2s/PRIVACY.md`
  kullanılabilir (depo herkese açık).

## 5. Arkadaşları eklemek

- **Arkadaşlar için: Dış test (External).** TestFlight → External Testing →
  **+** ile bir grup aç ("Arkadaşlar"), yapıyı (build) gruba ekle, sonra
  **Public Link**'i aç ve bağlantıyı arkadaşlarına gönder (en çok 10.000
  kişi). İlk sürüm kısa bir Apple incelemesinden (Beta App Review, genelde
  1 gün) geçer; sonraki sürümler çoğunlukla hemen yayınlanır.
- **İç test (Internal):** Yalnızca App Store Connect'te ekibine kullanıcı
  olarak eklediğin kişiler (en çok 100); inceleme beklemez. Kendin denemek
  için en hızlı yol.

Arkadaşın: App Store'dan **TestFlight**'ı kurar, davet e-postasındaki ya da
bağlantıdaki "Kabul et / Kur"a basar.

## iPhone'da bilmen gerekenler

- PipPop'un sunucusu yok; bu yüzden uygulama **kapalıyken mesaj gelmez ve
  bildirim de gösterilemez**. Mesajlar ve bildirimler uygulama açıkken (ya da
  yeni arka plana alınmışken, birkaç saniye) gelir; kapalıyken gönderilen
  mesajlar karşı taraf ya da ortak arkadaşlar çevrimiçiyken taşınır ve
  uygulama açılınca gelir.
- Tor köprüleri iPhone'da henüz yok.

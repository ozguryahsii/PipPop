# PipPop'u TestFlight ile arkadaşlara dağıtmak

TestFlight, Apple'ın deneme dağıtımıdır: arkadaşların App Store'daki
**TestFlight** uygulamasıyla PipPop'u kurar, her yeni sürümü oradan alır.
Kurulan deneme sürümü 90 gün çalışır.

Bunun için **ücretli Apple Developer üyeliği** gerekir (ücretsiz Apple ID ile
olmaz). Aşağıdaki adımlar Mac'te yapılır; bilgilerini kimseyle paylaşman
gerekmez.

## 1. Bir kerelik hazırlık

1. **Ekip:** Xcode → Settings (⌘,) → Accounts → Apple ID'ni seç. Sağda
   ücretli ekibin görünmeli ("(Personal Team)" *olmayan* satır). O satırın
   10 karakterlik ekip kodunu (Team ID) not et. developer.apple.com →
   Account → Membership details'ta da yazar.
2. **Uygulama kaydı:** [App Store Connect](https://appstoreconnect.apple.com)
   → Apps → **+** → New App:
   - Platform: iOS, Name: **PipPop** (alınmışsa "PipPop Messenger" gibi bir ad),
   - Primary language: Turkish,
   - Bundle ID: listede **app.pippop.messenger** yoksa önce
     developer.apple.com → Certificates, IDs & Profiles → Identifiers → **+**
     → App IDs → App → Explicit: `app.pippop.messenger` ile oluştur.
     Başka bir hesapta kayıtlıysa (örn. ücretsiz "Personal Team"
     denemelerinde) kendine ait bir kimlik seç, örn. `com.adin.pippop`, ve
     aşağıdaki komutlarda `PIPPOP_BUNDLE_ID=com.adin.pippop` ekle.
   - SKU: `pippop` (sadece sana görünür).
3. **Transporter:** Mac App Store'dan ücretsiz **Transporter** uygulamasını
   kur ve Apple ID'nle giriş yap.

## 2. Her yeni sürümde

```
cd ~/PipPop
git pull
APPLE_DEVELOPMENT_TEAM=<ücretli ekibin kodu> ./scripts/ios-xcode.sh testflight
```

Betik App Store için imzalı paketi oluşturur (imza sertifikasını Xcode
kendisi alır) ve Masaüstü'ne `PipPop_<sürüm>_<yapı>_TestFlight.ipa` olarak
koyar. Her pakete tarih-saatten yeni bir yapı numarası verilir; Apple aynı
numarayı ikinci kez kabul etmez.

Sonra **Transporter**'ı aç, dosyayı pencereye sürükle, **Teslim Et**
(Deliver) de. 10-30 dakika içinde App Store Connect → PipPop → TestFlight'ta
görünür.

## 3. İlk yüklemede sorulanlar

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
  `https://github.com/ozguryahsii/pippop/blob/main/PRIVACY.md` kullanılabilir
  (dosya ana dala geldiğinde).

## 4. Arkadaşları eklemek

- **İç test (Internal):** App Store Connect'te ekibine eklediğin kişiler
  (en çok 100). Apple incelemesi beklemeden hemen kurabilirler.
- **Dış test (External):** E-posta ile ya da **herkese açık bağlantı**
  (Public Link) ile en çok 10.000 kişi. İlk sürüm kısa bir Apple incelemesinden
  (Beta App Review, genelde 1 gün) geçer.

Arkadaşın: App Store'dan **TestFlight**'ı kurar, davet e-postasındaki ya da
bağlantıdaki "Kabul et / Kur"a basar.

## iPhone'da bilmen gerekenler

- PipPop'un sunucusu yok; bu yüzden uygulama **kapalıyken mesaj gelmez ve
  bildirim de gösterilemez**. Mesajlar ve bildirimler uygulama açıkken (ya da
  yeni arka plana alınmışken, birkaç saniye) gelir; kapalıyken gönderilen
  mesajlar karşı taraf ya da ortak arkadaşlar çevrimiçiyken taşınır ve
  uygulama açılınca gelir.
- Tor köprüleri iPhone'da henüz yok.

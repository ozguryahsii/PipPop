# PipPop – Secure Messenger

Tamamen anonim, sunucusuz, uçtan uca şifreli mesajlaşma. Mesajlar cihazdan
cihaza zıplayarak (Bluetooth / Wi-Fi / yerel ağ, ileride Tor) iletilir.

- **Hiçbir bilgi istenmez.** Hesap = cihazda üretilen anahtarlar. Telefon,
  e-posta, isim yok.
- **Hiç sunucu yok.** Kişi ekleme yalnızca QR kodu veya kart metnini
  kopyala-yapıştır ile yapılır.
- **Aracılar hiçbir şey göremez.** Mesajı taşıyan yabancı cihazlar içeriği,
  göndereni ve alıcıyı göremez.

## Durum

| Aşama | Durum |
|---|---|
| 1. Rust çekirdek: kimlik, şifreleme, grup, dosya, kasa, mesh yönlendirme | ✅ bu sürüm |
| 2. Masaüstü uygulama (Flutter, Windows + macOS) | ⏳ sırada |
| 3. Yerel ağ (LAN/Wi-Fi) mesh taşıma + simülasyon ekranı | ⏳ |
| 4. Tor taşıma (uzak mesafe, anonim) | ⏳ |
| 5. GitHub Actions ile `.exe` / `.dmg` kurulum dosyaları | ⏳ |
| 6. Bluetooth LE mesh | ⏳ |
| 7. Android, ardından iOS | ⏳ |
| 8. Bağımsız güvenlik denetimi | ⏳ |

## Mimari

```
┌──────────────────────────────────────────────────────────────┐
│ Uygulama (Flutter – Windows, macOS, sonra Android/iOS)        │
├──────────────────────────────────────────────────────────────┤
│ core/  (Rust, tüm platformlarda ortak)                        │
│   identity   anahtarlar, token kullanıcı adı, kişi kartı      │
│   engine     kişiler, Olm oturumları, gruplar, geçmiş         │
│   protocol   şifreli mesaj formatları                         │
│   envelope   mühürlü mesh paketi (HPKE) + boyut gizleme       │
│   attachment parçalı şifreli dosya aktarımı                   │
│   media      fotoğraf: EXIF/GPS silme, küçültme               │
│   vault      cihazdaki şifreli kasa (Argon2id)                │
│   mesh       sakla-taşı-ilet (store-carry-forward) yönlendirme│
├──────────────────────────────────────────────────────────────┤
│ Taşıma: yerel ağ · Bluetooth LE · Wi-Fi · Tor                 │
└──────────────────────────────────────────────────────────────┘
```

## Kimlik ve token

Hesap oluştururken cihazda dört anahtar üretilir:

- **Ed25519** imza anahtarı
- **Curve25519** kimlik anahtarı
- **Curve25519** ön-anahtar (pre-key)
- **X25519** gelen kutusu anahtarı

**Kişi kartı** (`pippop1.…`) bu dört açık anahtarı ve bir imzayı içerir;
yaklaşık 260 karakterdir, QR koduna rahatça sığar. Paylaşılan şey budur.

**Token** (`PIP-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`) bu anahtarların 120 bitlik
parmak izidir. Bir yerde aranmaz, çünkü sunucu yok. Yüz yüze veya telefonda
"doğru kişiyi mi ekledim?" diye karşılaştırmak içindir.

Kartı sadece bir tarafın taraması yeterlidir. İlk mesaj göndericinin kartını
da taşır; alıcı bunu bir **kişi isteği** olarak görür ve kabul eder ya da
engeller.

## Şifreleme

| Ne | Nasıl |
|---|---|
| Birebir mesaj | **Olm**: 3DH anahtar anlaşması + **Double Ratchet**. Her mesaj ayrı anahtarla şifrelenir; ileriye dönük gizlilik (forward secrecy) ve ele geçirme sonrası iyileşme sağlar. |
| Grup mesajı | **Megolm** (Sender Keys): her üyenin kendi zincir anahtarı vardır ve birebir kanallardan dağıtılır. Üye çıkınca/çıkarılınca anahtarlar yenilenir. Üye listesi yönetici tarafından **Ed25519 ile imzalanır**. |
| Mesh zarfı | **HPKE** (RFC 9180, X25519 + HKDF-SHA256 + ChaCha20-Poly1305), her pakette yeni geçici anahtar. Pakette **alıcı ve gönderici alanı yoktur**: her cihaz her paketi kendi anahtarıyla açmayı dener, sadece gerçek alıcı başarır. İçerik sabit boyutlara (256 B … 64 KiB) doldurulur. |
| Fotoğraf/dosya | Rastgele 256 bit anahtar, **XChaCha20-Poly1305**, 30 KiB'lik parçalar. Sıra, sayı ve son parça doğrulanır; SHA-256 ile bütünlük kontrolü yapılır. Fotoğraflar yeniden kodlanır, **EXIF/GPS silinir**. |
| Cihazdaki veriler | **Argon2id** (64 MiB, 3 tur) ile paroladan türetilen anahtar + XChaCha20-Poly1305. |

Olm ve Megolm için kendi şifrelememizi yazmadık. Matrix/Element'in
kullandığı, bağımsız güvenlik denetiminden geçmiş
[vodozemac](https://github.com/matrix-org/vodozemac) kütüphanesini
kullanıyoruz.

## Mesh nasıl çalışır?

İki cihaz karşılaştığında şu üç adım işler:

1. **Have:** "Bende şu paketler var."
2. **Want:** "Şunlar bende yok."
3. **Packet:** Eksik paketler aktarılır.

Her cihaz paketleri süreleri dolana kadar (varsayılan 3 gün, en fazla 7 gün,
en fazla 24 sıçrama) taşır ve karşılaştığı herkese iletir. Kendine gelen
paketleri de iletmeye devam eder; böylece dışarıdan bakan biri hangi cihazın
alıcı olduğunu anlayamaz.

Simülasyon testinde 40 cihaz bir parkta rastgele dolaşıyor. Birbirine hiç
yaklaşmayan iki kişi arasında mesaj, simüle edilmiş ~1,5 saatte ulaştı ve
teslim bildirimi geri döndü. Aradaki 38 cihaz paketleri taşıdı ama hiçbirini
açamadı.

## Bilinen sınırlar (dürüst liste)

- **Henüz bağımsız güvenlik denetimi yapılmadı.** Gerçek gizlilik gerektiren
  durumlarda bu sürüme güvenmeyin.
- Kuantum sonrası (post-quantum) koruma henüz yok. vodozemac ve HPKE bunu
  eklemeye hazır (X-Wing); paket boyutunu büyüttüğü için sonraki aşamaya
  bırakıldı.
- Kartta paylaşılan ön-anahtar sabittir. Bu sadece *ilk* mesajın ileriye
  dönük gizliliğini zayıflatır; sonraki mesajlar Double Ratchet ile
  korunur. Yüz yüze QR taramada tek kullanımlık anahtar eklemek planlanıyor.
- Mesh'te spam/taşma koruması (hız sınırı, iş kanıtı) henüz yok.
- Kişi isteği aşamasındaki birinden gelen dosyalar otomatik indirilmez, sadece
  önizleme gösterilir.
- Mesaj geçmişi şimdilik tek bir şifreli dosyada tutuluyor; büyük
  geçmişler için şifreli veritabanına geçilecek.

## Geliştirme

```bash
cargo test -p pippop-core                     # tüm testler
cargo test -p pippop-core --release \
  --test mesh_simulation -- --nocapture       # kalabalık simülasyonu
```

Her gönderimde testler GitHub Actions'ta Windows, macOS ve Linux'ta
otomatik çalışır.

# PipPop güvenlik modeli ve denetim durumu

## Güvenlik açığı bildirmek

Bir açık bulursanız lütfen herkese açık issue açmayın. GitHub'daki
**Security → Report a vulnerability** (özel bildirim) özelliğini kullanın.

## Denetim durumu

| | |
|---|---|
| Bağımsız (üçüncü taraf) denetim | **Yapılmadı.** |
| İç inceleme | Yapıldı (Aralık 2026). Bulgular aşağıda. |
| Otomatik testler | Her gönderimde Windows/macOS/Linux'ta 60 test + mesh simülasyonu. |

Bir yazılımın kendi geliştiricisinin incelemesi bağımsız denetim yerine
geçmez. Gerçek denetim için önerilen yol:

1. **NLnet / NGI Zero** fonuna başvuru. Açık kaynak gizlilik projelerine
   ücretsiz güvenlik denetimi (Radically Open Security) sağlıyorlar.
2. **Open Technology Fund – Red Team Lab:** Açık kaynak gizlilik/sansür
   karşıtı araçlara ücretsiz denetim.
3. Ücretli: Cure53, Trail of Bits, Least Authority, NCC Group.

Denetimde öncelik sırası: `core/src/envelope.rs`, `core/src/engine.rs`
(kişi isteği, grup imzaları, süre senkronizasyonu), `core/src/attachment.rs`,
`desktop/src/net/*`.

## Tehdit modeli

### Korunan

- **Mesaj içeriği:** Uçtan uca şifreli (Olm/Megolm). Taşıyan cihazlar,
  ağ yöneticisi, Tor röleleri okuyamaz.
- **Kim kiminle konuşuyor:** Mesh paketlerinde gönderici/alıcı alanı yoktur,
  boyutlar sabit kovalara doldurulur, her paket herkese iletilir. Tor
  bağlantılarında iki tarafın IP adresi birbirinden ve dışarıdan gizlidir.
- **Kuantum bilgisayar ile "şimdi kaydet, sonra çöz":** Dış zarf X-Wing
  (ML-KEM-768 + X25519) ile mühürlenir. Kaydedilen trafiği çözmek için hem
  X25519 hem ML-KEM'in kırılması gerekir.
- **Cihaz çalınması (kilitliyken):** Tüm veriler Argon2id ile korunan şifreli
  kasada. Güçlü parola zorunlu (en az 12 karakter, zxcvbn puanı ≥ 3).
- **Kilit ekranında tahmin:** Yanlış parolalarda artan bekleme (3→5 dk,
  6→30 dk, 9→2 sa, 12+→24 sa; saat geri alınarak kısaltılamaz) ve isteğe
  bağlı X yanlışta silme. *Sınır:* Sayaç düz bir dosyadadır
  (`attempts.json`); dosyaları kopyalayıp başka yerde deneyen birini
  durdurmaz. Ona karşı koruma güçlü parola + Argon2'dir.
- **Başında kimse yokken açık bırakılan cihaz:** Otomatik ekran kilidi
  (varsayılan 5 dk). Ekran kilidinde anahtarlar bellekte kalır (mesaj alımı
  ve taşıma sürsün diye); bellek dökümü alabilen birine karşı tam kilit
  (🔒) kullanılmalı.
- **Ekran kaydı/paylaşımı:** Pencere içerik korumalı (Windows
  `WDA_EXCLUDEFROMCAPTURE`, macOS `NSWindowSharingNone`). macOS 15+ bazı
  ScreenCaptureKit araçları bunu yok sayabilir; Windows ve macOS'ta CI dışında
  elle doğrulanmadı.
- **Sahte kişi:** Token, anahtarların 120 bitlik parmak izidir. Yüz yüze
  karşılaştırılırsa araya girme (MITM) anlaşılır; kişi "doğrulandı" olarak
  işaretlenir. Anahtarı değişen kişi aynı token'la gelemez, yeni ve
  doğrulanmamış bir istek olarak (uyarıyla) görünür.
- **Mesaj kaybı:** Gönderen, onay gelene kadar paketleri saklar ve yeniler
  (sabitlenmiş paketler taşıyıcı sınırlarından muaf). Taşıyıcılar 30 gün,
  en fazla 64 sıçrama.
- **Spam / ağı doldurma:** İş kanıtı, bağlantı başına hız sınırı, depo payı,
  bağlantı sayısı sınırı.
- **Yedek dosyası:** Kasa ile aynı şifreleme (Argon2id + XChaCha20-Poly1305),
  ayrı bir yedek parolasıyla. Dosyayı ele geçiren, parolayı tahmin etmek
  zorundadır.
- **Zorla açtırma (panik parolası):** Panik parolası girilince veriler
  sessizce silinir ve boş bir hesap açılır. `guard.pipvault` dosyası her
  zaman vardır ve her zaman bir Argon2 çalıştırır; panik parolası ayarlı
  değilse rastgele veridir. Böylece panik parolasının var olup olmadığı
  dosyalardan veya açılış süresinden anlaşılmaz.
- **Durum bilgisi:** Yalnızca kabul edilmiş kişilere, birebir şifreli mesaj
  olarak gider (10 dakika geçerli). Görünmez modda "çevrimdışı" gönderilir,
  okundu bilgisi gitmez.

### Korunmayan

- **Kilidi açık, ele geçirilmiş cihaz** (kötü amaçlı yazılım, ekran kaydı).
- **Karşı tarafın ekran görüntüsü / kopyası.** Kaybolan mesajlar bunu
  engellemez.
- **Köprü satırları** cihazda `config.json` içinde şifresiz durur (Tor'un
  kendi önbelleği de köprü bilgisini şifresiz tutar). Cihaza erişen biri
  köprü kullandığınızı görebilir.
- **Yerel ağda varlık:** Aynı Wi-Fi'deki biri, PipPop çalışan bir cihaz
  olduğunu yayın paketlerinden görebilir (kim olduğunu değil).
- **Çok güçlü küresel gözlemci:** Tor'un genel sınırları geçerlidir
  (uçtan uca zamanlama analizi).
- **Kurtarma kelimeleri** tüm kimliktir. Kelimeleri gören biri token'ınızı
  ve Tor adresinizi alıp sizin yerinize mesaj alabilir/gönderebilir.
- **Silme sonrası izler:** Dosyaların üstüne rastgele veri yazılır, ama
  SSD'ler ve işletim sistemi (takas, gölge kopya, Time Machine) eski
  kopyaları tutabilir. Tam disk şifrelemesi önerilir. Uygulama o oturumda
  Tor'u zaten başlatmışsa eski Tor klasörü bir sonraki açılışta silinir
  (onion anahtarı hemen silinir).
- **Panik parolasını bilen saldırgan:** PipPop'u tanıyan biri, boş bir
  hesabın panik silmesi olabileceğinden şüphelenebilir. Panik parolası
  silmeyi gizler, silmenin olabileceği ihtimalini gizlemez.
- **Durum ve trafik:** Görünmez mod kişilerinizden gizler; yerel ağdaki
  veya Tor'daki trafiğiniz (içeriği değil) yine görülebilir.
- **Kartın paylaşıldığı kanal:** Kartı güvenmediğiniz bir kanaldan
  gönderirseniz, token karşılaştırması yapılmadıkça MITM mümkündür.

### Bilinen kriptografik sınırlar

- İç katman (Olm/Megolm) klasik kriptografidir. Saldırgan hem trafiği kaydedip
  hem de ileride alıcının **gelen kutusu anahtarını** çalarsa, dış katman
  açılır ve koruma klasik seviyeye (X25519 tabanlı Double Ratchet) iner.
  Matrix'in PQ-Olm çalışması olgunlaşınca iç katman da güncellenecek.
- Kartta yayınlanan ön-anahtar (fallback key) sabittir; bu yalnızca bir
  oturumun **ilk** mesajının ileriye dönük gizliliğini zayıflatır.
- Grup üyelik değişiklikleri yöneticinin imzasıyla korunur; yönetici
  anahtarının çalınması grubu ele geçirmeye izin verir.

## İç inceleme bulguları (Aralık 2026)

| # | Bulgu | Durum |
|---|---|---|
| 1 | Fallback key yayınlanmış işaretlendiği için yeni oturumlar kurulamıyordu | Düzeltildi |
| 2 | Yabancıdan gelen dosya parçaları belleği doldurabiliyordu | Düzeltildi: yabancı ekleri indirilmez, sahipsiz parça sınırı 400 |
| 3 | Yabancı grup daveti kişi isteği gibi görünüyordu | Düzeltildi: imzalı grup durumu doğrulanıyor |
| 4 | Sınırsız eşzamanlı bağlantı: tek makine çok bağlantı açıp spam payını katlayabiliyordu | Düzeltildi: 48 bağlantı, 16 bekleyen el sıkışma |
| 5 | Tor, TLS sağlayıcısı seçilmediği için açılışta çöküyordu | Düzeltildi |
| 6 | Arayüzde dışarıdan gelen metin | Kontrol edildi: yalnızca `textContent`; sıkı CSP; `innerHTML` sadece yerel üretilen QR SVG için |
| 7 | Dosya yolu enjeksiyonu (ek kimliği) | Kontrol edildi: kimlikler 32 hex karakterle doğrulanıyor |
| 8 | Yerel ağda sahte beacon ile rastgele adrese bağlantı denetilebilir | Kabul edildi (düşük): yalnızca 24 baytlık el sıkışma gönderilir |
| 9 | Ayar değişince Tor yeniden başlatılamıyordu (eski örnek kilidi bırakmıyordu); iptal edilen bağlanma "hazır" görünüyordu | Düzeltildi: oturum boyunca tek Tor örneği, ayarlar yerinde uygulanıyor, durum Arti'nin gerçek ilerlemesinden okunuyor |
| 10 | Kod imzası yok (kurulum dosyaları) | Açık: Apple Developer ID ve Windows kod imzalama sertifikası gerekli |
| 11 | Yedekten dönen cihaz eski Olm/Megolm oturumunu sürdürürse mesaj anahtarı tekrar kullanılabilirdi | Tasarımla önlendi: geri yüklemede her kişiyle yeni oturum, her grupta yeni anahtar; kişiler bunu otomatik uygular (test edildi) |
| 12 | Panik parolası, hesap parolasından daha hızlı/yavaş yanıt verirse varlığı anlaşılırdı | Önlendi: iki Argon2 kontrolü her zaman paralel çalışır, koruma dosyası her zaman var |
| 13 | Durum yanıtlarının iki cihaz arasında sonsuz döngüye girmesi | Önlendi: her taraf ilk duyduğu duruma yalnızca bir kez yanıt verir (test edildi) |
| 14 | Kişi isteğiyle gelen ilk mesaj, kabulden sonra onaylanmadığı için gönderende sonsuza dek bekliyordu | Düzeltildi: kabul edince önceki mesajlar için onay gider (test edildi) |
| 15 | Kilit ekranında sınırsız parola denemesi | Düzeltildi: artan bekleme süreleri; panik ve hesap parolası aynı sayaçtan geçer |

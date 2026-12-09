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

## İkinci iç inceleme (0.5.0, Aralık 2026)

| # | Bulgu | Durum |
|---|---|---|
| 16 | Silinen ya da süresi dolan mesaj, eski paketi yeniden gönderen biri tarafından geri getirilebiliyordu; ilk mesaj (PreKey) tekrar oynatılınca yeni oturum açılıyordu | Düzeltildi: silinen mesaj kimlikleri ve kullanılmış ön-anahtar oturumları kasada tutulur, görülen paketler yeniden başlatmada hatırlanır (test edildi) |
| 17 | Yabancılar sınırsız kişi isteği ve mesaj bırakabiliyordu | Düzeltildi: en fazla 50 açık istek (en eskisi düşer), kabul edilmemiş kişi başına 20 mesaj, cevapsız istek 30 günde silinir (test edildi) |
| 18 | Grup üyesi özelden yazınca doğrudan sohbet açılıyor, dosyası indiriliyordu | Düzeltildi: kişi isteğine döner, dosyası indirilmez; Tor adresi değişikliği 10 dakikada bir ile sınırlı (test edildi) |
| 19 | Yerel ağdan ve Tor'dan gelen bağlantılar tüm bağlantı hakkını doldurabiliyordu | Düzeltildi: gelen 16 / giden 32 bağlantı ayrı sayılır, yerel ağ ve Tor için ayrı el sıkışma kuyrukları, IP başına 3 yerel bağlantı, kısa el sıkışma süreleri |
| 20 | Görünmez modda Tor üzerinden gelen bağlantılar kabul ediliyordu (çevrimiçi olduğun anlaşılırdı) | Düzeltildi: görünmezken gelen Tor bağlantıları reddedilir |
| 21 | Yerel ağda "Have" duyuruları mesaj trafiğini anında ele veriyordu; yerel olmayan adresten beacon kabul ediliyordu | Düzeltildi: duyurular toplanıp karıştırılarak 2–6 saniyede bir gönderilir; yalnızca yerel adresler ve 1024 üstü portlar kabul edilir; Ayarlar → Ağ'da uyarı var |
| 22 | Arayüz, dosya yollarını Rust'a kendisi veriyordu | Düzeltildi: dosya seçme/kaydetme pencereleri Rust tarafında açılır; arayüzün dosya penceresi izni kaldırıldı |
| 23 | Tor köprü listesi `config.json`'da şifresiz duruyordu | Düzeltildi: köprüler `settings.pipvault` içinde şifreli; eski dosyadan ilk açılışta taşınır |
| 24 | Deneme sayacı Argon2'den sonra yazılıyordu; uygulamayı kontrol sırasında kapatmak ya da paralel denemek sayacı atlatabilirdi | Düzeltildi: deneme önce yanlış sayılıp yazılır, doğru parolada sıfırlanır; denemeler sırayla çalışır |
| 25 | "X yanlış denemede sil" ayarı `config.json`'da görünür | Kabul edildi: kilit ekranında parola bilinmeden okunabilmesi gerekir. Bu ayar yalnızca uygulamanın kendi kilit ekranını korur; dosyaları kopyalayan biri zaten başka yerde dener. Asıl koruma güçlü paroladır |
| 26 | Bağımlılıklarda bilinen açıklar (`rsa` Marvin, `crypto-bigint` zamanlama) | İncelendi: Arti üzerinden gelir, yalnızca açık anahtarla doğrulama yapılır, etkilenmez (`.cargo/audit.toml`). CI her çalışmada `cargo audit` çalıştırır; eylemler commit'e sabitlendi; Dependabot açık |
| 27 | Kurulum dosyalarının doğruluğu kontrol edilemiyordu | Düzeltildi: her paketin içinde `SHA256SUMS.txt`, ayrıca iş akışı özetinde; kontrol adımları README'de |
| 28 | `serde_json` 1.0.154: güvenilmeyen girdide yığın taşması ve `RawValue` doğrulama atlaması (RUSTSEC-2026-0649, -0650) | Düzeltildi (0.5.1): 1.0.157. Ayrıca kurulum dosyaları artık yalnızca `cargo audit` temizse üretilir |
| 29 | Bildirimler kilit ekranında mesaj sızdırabilir | Tasarım (0.6.0): bildirimde mesaj metni hiçbir zaman yer almaz; varsayılan yalnızca "Yeni mesaj", gönderen adı isteğe bağlı, ekran kilitliyken ad da gösterilmez |
| 30 | Konum: hassas veri, harita bağlantısı | Tasarım (0.6.0): yalnızca kullanıcı onaylayınca bir kez okunur, takip yok, saklanmaz; gelen konum katı bir `geo:` biçimiyle ayrıştırılır; "Haritada aç" adresi pencereden değil Rust tarafında sayılardan kurulur (pencereye URL açma yetkisi verilmedi) |
| 31 | iPhone'da ekran görüntüsü | Kısmi (0.6.0, 0.7.0'dan beri her zaman açık; 0.7.1'de 0.6'nın düğmesinden kalan "kapalı" ayarı yüzünden açılmama hatası düzeltildi): Apple'ın belgelemediği güvenli katman yöntemi; art arda üç açılışta dokunma gelmezse o iPhone'da kapanır ve Ayarlar → Gizlilik bunu gösterir. Ekran kaydı/yansıtmada içerik gizlenir. Tek istisna ilk kurulumdaki kurtarma kelimeleri ekranı. Başka bir cihazla ekran fotoğrafı çekmeyi hiçbir şey engelleyemez |
| 32 | Tek gösterimlik fotoğraf | Tasarım (0.7.0): önizleme ve açıklama gönderilmez, alanda da gösterilmez; açıldığı anda "açıldı" sayılır ve dosya silinir (uygulama kapansa bile tekrar açılamaz); `attachment_data`/kaydetme/yedek bu dosyaları vermez; gönderen kopya tutmaz; açılmayan en geç 14 günde silinir. Değiştirilmiş bir istemci kuralları yok sayıp saklayabilir: bu, karşı tarafa güvenmeyi gerektirir |
| 33 | Sesli mesajda ses tanıma | Kısmi (0.7.0): "Sesimi gizle" (varsayılan açık) LPC vocoder ile ses tonu, vurgu ve ses tellerinin sesini atar, gırtlak boyunu her kayıtta rastgele kaydırır; ham kayıt saklanmaz/gönderilmez. Konuşma tarzı, şive ve kelime seçimi kalır; kesin anonimlik garantisi değildir |
| 34 | `pippop://` bağlantısı ve QR okuyucu | Tasarım (0.7.0): bağlantıdan gelen kart yalnızca izin verilen karakterlerle ve 8 KB sınırıyla kabul edilir, kilitliyken bekletilir ve kullanıcı "Ekle"ye basmadan eklenmez. Kamera yalnızca "QR kodu okut" basılınca açılır (yalnızca telefon izin dosyasında) |
| 35 | Arşiv / sessiz / okundu bilgisi kimle konuştuğunu gösterir | Tasarım (0.7.0): şifreli kasada (`EngineState.meta`) tutulur, `config.json`'da değil |

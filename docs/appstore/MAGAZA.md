# PipPop'u App Store'a göndermek: kopyala-yapıştır listesi

**Artık elle doldurmak gerekmiyor:** `.github/workflows/appstore.yml`,
`listing.json`'daki metinleri mağaza sayfasına kendisi girer. Geçerli metinler
`listing.json`'dadır; bu liste elle yapmak gerekirse diye duruyor. App Privacy
sorusu (3. bölüm) ve incelemeye gönderme elle yapılır.

Her alanın karşısındaki metni olduğu gibi kopyala. `<...>` olan yerleri sen
doldur. Ekran görüntüleri bu klasörde: `docs/appstore/screenshots/`
(1320 × 2868, 6.9" iPhone).

Önce: **Şikayet düğmeli yeni build**'i TestFlight'a yükle (adresi ekledikten
sonra). Gönderirken o build'i seçeceksin.

---

## 1. App Information (sol menü → General → App Information)

| Alan | Değer |
|---|---|
| Name | `PipPop` |
| Subtitle (Türkçe) | `Sunucusuz, şifreli mesajlaşma` |
| Category → Primary | `Social Networking` |
| Category → Secondary | `Utilities` |
| Content Rights | "No, it does not contain, show, or access third-party content" |
| Age Rating → Edit | Aşağıdaki 4. bölüm |

İngilizce de eklemek için sağ üstteki dil menüsü → **English (U.S.)** →
Subtitle: `Serverless encrypted messenger`

## 2. Pricing and Availability

- Price: **Free (0)**
- Availability: tüm ülkeler, **Fransa ve Çin hariç** (Çin, uçtan uca şifreli
  mesajlaşma için resmî güvenlik değerlendirmesi belgesi istiyor; Fransa için: şifreleme formunda "Fransa: Hayır"
  diyoruz; Fransa için ayrıca Fransız makamına şifreleme bildirimi gerekir)

## 3. App Privacy

- Privacy Policy URL:
  `https://github.com/ozguryahsii/pippop/blob/claude/epic-gates-oywy2s/PRIVACY.md`
- **Get Started** → "Do you or your third-party partners collect data from
  this app?" → **No, we do not collect data from this app** → Save →
  **Publish**.

(Doğru cevap bu: mesajlar cihazdan cihaza gider, bize hiçbir şey gelmez.
Şikayet e-postasını kullanıcı kendisi, kendi isteğiyle gönderir.)

## 4. Age Rating (yaş sınırı soruları)

Hepsine **None / No**, şunlar hariç:

| Soru | Cevap |
|---|---|
| User-Generated Content / Messaging and Chat | **Yes** |
| Unrestricted Web Access | No |
| Gambling, Contests, Loot boxes | No |
| Parental Controls / Age Assurance | No |

Apple sonucu kendisi hesaplar (büyük ihtimalle 13+ ya da 16+).

## 5. Sürüm sayfası (sol menü → iOS App → 0.7.1 Prepare for Submission)

### Previews and Screenshots → iPhone 6.9" Display
`docs/appstore/screenshots/` içindeki 6 dosyayı sırayla sürükle:
1-sohbetler, 2-sohbet, 3-kilit, 4-sohbet-koyu, 5-gizlilik, 6-kisi-ekle.

### Promotional Text (170 karakter)
```
Telefon numarası yok, sunucu yok, reklam yok. Mesajların uçtan uca şifreli; aynı Wi-Fi'de doğrudan, uzaktayken Tor üzerinden gider.
```

### Description
```
PipPop, sunucusu olmayan, uçtan uca şifreli bir mesajlaşma uygulamasıdır. Mesajların hiçbir şirketin sunucusundan geçmez: aynı Wi-Fi'deyseniz doğrudan cihazdan cihaza, uzaktaysanız Tor ağı üzerinden gider.

TELEFON NUMARASI YOK
Hesap açmak için telefon, e-posta ya da isim istenmez. Seni yalnızca kişi kartını verdiğin insanlar bulabilir. Kimliğin, kısa bir token'dır (PIP-XXXX-XXXX).

GERÇEKTEN UÇTAN UCA
• Mesajlar, fotoğraflar, sesli mesajlar ve dosyalar yalnızca senin ve konuştuğun kişinin cihazında açılabilir.
• Kişinin token'ını yüz yüze karşılaştırıp "doğrulandı" olarak işaretleyebilirsin.
• Gruplar da uçtan uca şifrelidir.

GİZLİLİK İÇİN YAPILDI
• Kaybolan mesajlar: sohbet başına süre seç.
• Tek gösterimlik fotoğraflar.
• "Sesimi gizle": sesli mesajlar cihazında robot sesine çevrilir.
• Uygulama kilidi, otomatik kilit ve panik parolası.
• Görünmez mod: çevrimiçi olduğunu kimse görmez.
• Bildirimlerde mesajın içeriği hiç gösterilmez.
• Ekran görüntüsü ve uygulama değiştiricide içerik gizlenir.

KONTROL SENDE
• Kişi isteklerini kabul et, reddet, engelle ya da şikayet et.
• 24 kurtarma kelimesiyle kimliğini yeni bir telefona taşı.
• Reklam yok, analiz yok, takip yok.

AÇIK KAYNAK
PipPop'un tüm kodu GPL-3.0 lisansıyla herkese açıktır; nasıl çalıştığını herkes inceleyebilir.

Not: Sunucu olmadığı için mesaj, karşı taraf çevrimiçi olduğunda ya da ortak kişilerinizin cihazları üzerinden ulaşır.
```

### Keywords (100 karakter)
```
mesajlaşma,şifreli,gizli,güvenli,sohbet,tor,sunucusuz,uçtan uca,mesaj,gizlilik,anonim,p2p,yerel ağ
```

### Support URL
```
https://github.com/ozguryahsii/pippop/issues
```

### Marketing URL (isteğe bağlı)
```
https://github.com/ozguryahsii/pippop
```

### Version / Copyright
- Copyright: `2026 <adın soyadın>`

### Build
**Add Build** → şikayet düğmeli en yeni 0.7.1 build'ini seç.

### App Review Information
- Sign-in required: **kapalı** (işareti kaldır). Hesap cihazda açılır; giriş yok.
- Contact Information: `<adın>`, `<soyadın>`, `<telefonun>`, `<e-postan>`
  (bunları sadece Apple görür).
- Notes (aşağıdakini olduğu gibi yapıştır):

```
PipPop is a serverless, end-to-end encrypted messenger. There is no account server and no sign-in: on first launch the app asks for a password and creates the account on the device.

How to test messaging (two devices needed, because there is no server):
1. Install PipPop on two iPhones on the same Wi-Fi and create an account on each (any password).
2. On device A tap the token at the top left → "Copy my card", and send the card text to device B (e.g. AirDrop, Notes) — or on device B tap "+ Add contact" → "Scan QR code" and scan device A's QR code.
3. On device B paste the card in "+ Add contact" and tap "Add". Device A immediately shows "Wants to add you as a contact" → "Accept".
4. Now both can send texts, photos, voice messages, files and locations. On the same Wi-Fi messages arrive directly; elsewhere they go over the Tor network (the first Tor connection can take up to a minute).

User safety (Guideline 1.2):
- Nobody can message you unless you share your card; strangers arrive only as a contact request that you accept, decline, block or report.
- "Report" (on a request, or in a chat → ••• menu) blocks the person and opens a ready e-mail to our support address with only their token and the reason. Blocked people can no longer reach you.

Encryption: standard algorithms only (X25519, Ed25519, ML-KEM, AES-256, ChaCha20-Poly1305, SHA-256, Argon2) plus Tor. No data is collected; there are no ads or analytics.

The app uses the local network (to find contacts on the same Wi-Fi), the camera (photos, QR codes), the microphone (voice messages) and location (only when the user taps "Send location").

Source code (GPL-3.0): https://github.com/ozguryahsii/pippop
```

### Version Release
**Manually release this version** seç (onay gelince yayına ne zaman
çıkacağına sen karar verirsin).

## 6. Gönder

Sağ üstte **Add for Review** → **Submit for Review**.

Şifreleme soruları çıkarsa TestFlight'taki gibi cevapla: standart
algoritmalar, Fransa **Hayır**.

## Bilmen gerekenler

- İnceleme genelde 1-3 gün sürer; şifreli mesajlaşma uygulamalarında daha
  uzun sürebilir. Apple soru sorarsa ya da reddederse mesajı bana gönder,
  cevabı birlikte hazırlarız.
- Apple incelemecisi iki cihazla deneme yapamazsa "mesajlaşmayı test
  edemedim" diyebilir. O durumda bir **tanıtım videosu** isteyebilir;
  telefonla ekran kaydı yeterli olur.
- Mağazaya çıkan sürüm ile TestFlight birbirinden bağımsızdır; TestFlight'a
  build göndermeye devam edebiliriz.

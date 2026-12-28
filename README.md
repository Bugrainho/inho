# INHO

Rust ile yazılmış iPhone tarayıcısı. iOS 16 ve üzeri gerekir. Sayfaları iPhone'un kendi motoru (WebKit) gösterir.

> **Durum: 0.1.0, ilk deneme sürümü.** GitHub'daki sanal iPhone'da çalışıyor, gerçek iPhone'da henüz denenmedi.

## Telefona yükleme

Derlemeyi GitHub yapar, Mac gerekmez.

1. Repoda **Actions** sekmesini aç, en son yeşil **iPhone** çalışmasına gir.
2. En alttaki **INHO-ipa** dosyasını bilgisayara indir, zip'ten çıkar.
3. Windows'a [Sideloadly](https://sideloadly.io) kur. iTunes'un Apple'ın sitesindeki sürümü gerekir, Microsoft Store sürümü çalışmaz.
4. iPhone'u kabloyla bağla, `INHO.ipa` dosyasını seç, Apple hesabınla imzala.
5. iPhone'da **Ayarlar > Genel > VPN ve Aygıt Yönetimi** içinden hesabına güven.
6. **Ayarlar > Gizlilik ve Güvenlik > Geliştirici Modu**'nu aç, telefon yeniden başlasın.

Ücretsiz Apple hesabıyla uygulama 7 gün çalışır, sonra 4. adım yinelenir. Verilerin silinmez, yeter ki uygulamayı kaldırma.

## Yapı

| Klasör | İçerik |
|---|---|
| `core/` | Tarayıcı mantığı ve SQLite. iPhone'a bağlı değildir, Windows sürümünde de kullanılabilir. |
| `ios/` | iPhone katmanı: sekmeler, sayfalar, indirmeler. |
| `ui/index.html` | Arayüz. Web sayfalarından ayrı bir görünümde çalışır. |
| `vendor/webkit-ios/` | `objc2-web-kit` paketinin iOS'a uyarlanmış parçası. |

Arayüzü bilgisayarda denemek için: `cargo run -p inho`, ardından http://127.0.0.1:4173. Testler: `cargo test -p inho-core`.

## Bilinen eksikler

- Sekme sessize alma yok, iOS uygulamalara bu imkânı vermiyor.
- Varsayılan tarayıcı yapılamaz, Apple'ın özel iznini gerektiriyor.
- Kullanıcı adı ve parola penceresi (HTTP kimlik doğrulama) isteyen siteler açılmaz.
- Eklenti, parola yöneticisi ve cihazlar arası eşitleme yok.
- Geri ve ileri geçmişi, uygulama kapanınca saklanmaz. Sekmeler geri gelir.
- Çoğaltılan sekme aynı adresi baştan yükler.

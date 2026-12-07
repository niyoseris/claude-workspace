# Claude Workspace

macOS için Claude Code başlatıcısı. Kayıtlı klasörlerden (workspace) Claude Code açar; model ve effort seçimini yönetir; aynı pencerede birden fazla oturum çalıştırır; geçmiş session'ları tarihleriyle listeler ve devam eder.

> Claude Code'un yerine geçmez. Onu başlatan, çalışma klasörünü ve oturumları yöneten bir macOS kabuğudur. Asıl ajan, slash komutları, MCP, hook'lar ve plugin'ler Claude Code'un kendisidir.

## Ne yapar

- Native **klasör seçici** ile workspace ekler; workspace listesi kalıcıdır.
- Model kutusu Ollama Cloud modellerini `~/.ollama/api_key` ile çeker; yazılabilir, özel model adı kabul eder.
- Effort: `low`, `medium`, `high`, `xhigh`, `max`, `ultracode` (`ultracode` = xhigh + dinamik workflow).
- Her session kendi sekmesinde gömülü terminal (xterm.js + PTY) açar; **tek pencerede, farklı workspace'ler dahil birden fazla session aynı anda** çalışır. Sekmeler seçili workspace'e göre filtrelenir; başka workspace'in terminali görünmez ve odaklanmaz, böylece yanlış workspace'e yazı gitmez.
- **Shift+Enter** yeni satır, Enter gönderir.
- **Görev bildirimi:** Claude bir turu bitirdiğinde Dock ikonunda rozet + zıplama, sekme üstünde “görev tamamlandı” şeridi ve sekmede ✓ işareti gösterilir.
- **Effort görünürlüğü:** her sekmede ve session satırında effort rozeti (`low…max`, `ultracode`); session dosyasındaki `effort` alanından okunur, session'a dönünce o effort seçilir.
- **Düşünme seviyesi:** seçenekler seçili modelin Ollama `thinking.values` listesinden gelir (`false`, `low`, `high`, `max` gibi) + `otomatik` + `ultracode`; seviye Claude Code'a `--effort` olarak geçer. `kapalı` seçilirse istek yerel proxy ile Ollama'ya `thinking:{"type":"disabled"}` olarak iletilir; ayrıca `CLAUDE_CODE_DISABLE_THINKING=1`, `MAX_THINKING_TOKENS=0` ve settings'te `alwaysThinkingEnabled:false`, `maxThinkingTokens:0`, `thinking:"disabled"`, `thinkingDisplay:"omitted"` uygulanır.
- **Kullanım istatistikleri:** her session satırında toplam token, düşünme tokenı/süresi ve aktif süre; tooltip'te giriş/çıkış/cache kırılımı.
- **Süreçler:** sağ paneldeki “Süreçler” sekmesi aktif oturumun süreç ağacını (PID, komut, durum, CPU, RSS, süre) 2 saniyede bir yeniler.
- **UTF-8 terminal:** PTY `LANG`/`LC_ALL`/`LC_CTYPE=en_US.UTF-8` ile açılır; terminalden kopyalanan metin panoya NFC normalize edilerek yazılır (Türkçe karakterler).
- Session listesi: ilk insan mesajı, başlangıç zamanı, son aktivite ve effort; tıklayınca `--resume` ile devam eder.
- **Session taşıma:** session'ı sağ panelden bir workspace'e sürükleyip bırakınca JSONL, varsa `tool-results` klasörü ve içindeki `cwd` alanları hedef workspace'e taşınır; kaynak dosyanın yedeği alınır.
- **Dosyalar:** sağ paneldeki “Dosyalar” sekmesi workspace'i gezdirir; metin dosyaları önizlenir (ilk 256 KB), ikili dosyalar işaretlenir.
- Uygulama yeniden açıldığında son workspace/model/effort korunur.

## Claude Code'dan farkları

| Konu | Claude Code (terminal) | Claude Workspace |
|---|---|---|
| Başlatma | `cd proje && claude` | Kayıtlı workspace'i seç, başlat |
| Model / effort | `--model`, `--effort` | Model + Ollama `thinking.values` seviyeleri (`otomatik`, `kapalı`, model seviyeleri, `ultracode`) |
| Çoklu iş | Ayrı terminal sekmeleri | **Tek pencerede** sekmeler; farklı workspace'ler paralel |
| Geçmiş | `claude --resume` + doğru klasör | Tarih + ilk mesaj listesi; tıkla-devam |
| Ollama | `ollama launch claude` | Aynı komutu uygulama kendisi kurar |
| Terminal | Kendi terminalin | Gömülü xterm.js + PTY |
| Slash, MCP, hook, plugin, skill | Claude Code'un içinde | Aynen Claude Code'un içinde; uygulama araya girmez |
| Session dosyaları | `~/.claude/projects` | Yalnızca okunur; silinmez/değiştirilmez |

### Fark yaratan tasarım kararları

- **Workspace önce gelir:** klasör seçimi ve o klasörün geçmişi tek yerde.
- **Ajanı yeniden yazmaz:** Claude Code'u resmi giriş noktasından (`ollama launch claude`) başlatır; davranışı taklit etmez.
- **Çoklu oturum aynı pencerede:** her sekme ayrı PTY, ayrı scrollback; arka plandaki iş durmaz.
- **Workspace'e kilitli sekmeler:** seçili workspace değişince terminal ve sekmeler o workspace'e geçer; diğerleri arka planda çalışmaya devam eder ama görünmez.
- **Session dosyaları salt okunur:** uygulama geçmişi kendi formatına kopyalamaz.

### Ne değildir

- Claude Code'un fork'u veya yerine geçen bir ajan değil.
- IDE değil; kod düzenleme, diff/PR ekranı yok.
- Sohbet geçmişini yeniden çizen bir arayüz değil; terminali ve session listesini yönetir.

## Gereksinimler

- macOS 11+
- [Ollama](https://ollama.com) ve `ollama launch claude` kurulu
- Claude Code CLI (`~/.local/bin/claude`)
- Kaynaktan derlemek için Node.js 20+ ve Rust

## macOS izinleri

Workspace'ler genelde `Desktop`, `Documents` veya `Downloads` altında olduğu için macOS bu klasörlere erişimi ayrıca onaylatır. İlk oturumda **“Claude Workspace … erişmek istiyor”** uyarısı çıkarsa **Allow / İzin Ver** seçin.

`EPERM` veya “Can't read the current directory” alırsanız:

1. Uygulamadaki sarı **Ayarları aç** düğmesini kullanın veya **Sistem Ayarları → Gizlilik ve Güvenlik → Dosyalar ve Klasörler** bölümünde `Claude Workspace` için Desktop/Documents/Downloads'ı açın.
2. Gerekirse **Tam Disk Erişimi** listesine `~/Applications/Claude Workspace.app` ekleyin.
3. Uygulamayı kapatıp yeniden açın ve oturumu tekrar başlatın.

Uygulama `Info.plist` içinde `NSDesktopFolderUsageDescription`, `NSDocumentsFolderUsageDescription` ve `NSDownloadsFolderUsageDescription` açıklamalarını taşır; bu olmadan macOS izin istemeden erişimi reddedebilir.

## Kurulum ve çalıştırma

```bash
git clone https://github.com/niyoseris/claude-workspace.git
cd claude-workspace
npm install
npm run app:build          # .app üretir
npm run app:open           # üretilen uygulamayı açar
```

Geliştirme:

```bash
npm run tauri dev
```

Çıktı: `src-tauri/target/release/bundle/macos/Claude Workspace.app`

## Uygulamanın çalıştırdığı komut

```text
ollama launch claude --yes --model <model> -- --effort <effort> [--resume <session-id>]
```

Çalışma dizini seçilen workspace'tir. `PATH` içine `~/.local/bin`, `/opt/homebrew/bin` ve `/usr/local/bin` eklenir; böylece Finder'dan açılan uygulama `claude` ve `ollama` komutlarını bulur.

## Veri ve gizlilik

- Workspace/tercih durumu: `~/Library/Application Support/com.niyo.claudeworkspace/state.json`
- Teşhis: aynı klasördeki `boot.log` (her açılışta sıfırlanır)
- Görev hook'ları: aynı klasördeki `hooks/` (`settings-<oturum>.json` oturum kapanınca silinir; `notify.sh` paylaşılır, `events.log` uygulama tarafından boşaltılır). Hook, oturuma `--settings` ile eklenir; kullanıcı ayarlarınız korunur.
- Session'lar normalde yalnızca **okunur**: `~/.claude/projects/<proje>/*.jsonl`. Taşıma yapıldığında dosya hedef proje klasörüne yazılır ve kaynakta `<session-id>.jsonl.bak.<zaman>` yedeği bırakılır.
- Dosya ağacı yalnızca seçili workspace içinde gezinir; `..` ve workspace dışına çıkan symlink'ler reddedilir. `.git`, `node_modules`, `target`, `.venv`, `__pycache__` gibi ağır klasörler listede gösterilmez.
- Model listesi için `ollama.com` API'sine yalnızca yerel Ollama API anahtarıyla istek atılır. Session içerikleri hiçbir yere gönderilmez.

## Bilinçli sınırlar

- Yalnızca macOS; imzalama/notarization ve otomatik güncelleme yok.
- Sekmeler uygulama kapanınca kapanır; Claude Code session dosyaları kalır ve listeden resume edilir. Başka workspace'teki sekmeler çalışmaya devam eder, yalnızca gizlenir.
- Session silme/düzenleme yok; dosyalar Claude Code'a aittir. Taşıma yalnızca uygulamanın gördüğü oturumlar içindir; başka bir terminalde açık session'ı taşımak dosyayı bozabilir.
- Süreç ağacı yalnızca aktif sekmenin PTY kökünden türeyen süreçleri gösterir; başka terminalde başlatılan oturumlar görünmez.
- Effort, Claude Code'un session JSONL'ine yazdığı `effort` alanından okunur; alan yoksa “—” gösterilir.
- Düşünme kapalı oturumlar `127.0.0.1` üzerindeki yerel proxy'den geçer; proxy yalnızca `/v1/messages` isteğine `thinking:{"type":"disabled"}` ekler ve Ollama'ya iletir. Proxy başlatılamazsa eski davranışa düşer.
- Düşünme seviyesi değişikliği açık oturumda **Apply** ile `/effort` olarak gönderilir; düşünmeyi tamamen açma/kapama yalnızca yeni oturumda uygulanır. Resume, araç çubuğundaki güncel seçimi kullanır; session satırındaki kayıtlı effort yalnızca bilgi amaçlıdır.
- Düşünme tokenı sağlayıcı tarafından bildirilmezse (ör. Ollama/DeepSeek) satırda token yerine düşünme süresi gösterilir; tooltip “sağlayıcı bildirmedi” der.
- İstatistikler `~/.claude/projects` JSONL'inden okunur; dosya mtime/size değişmedikçe bellek önbelleğinden gelir. İlk tarama büyük geçmişte birkaç saniye sürebilir.
- Süre, istek başlangıcı ile son yanıt arasındaki model süresidir; kullanıcı düşünme/okuma süresi hariçtir.
- Dosya önizleme düz metindir; görsel/PDF/ikili önizleme ve sözdizimi renklendirmesi yoktur.
- Bildirim yalnızca uygulama açıkken çalışır; Notification Center'a gönderilmez. Dock rozeti, Dock zıplaması ve uygulama içi şerit kullanılır. Her tamamlanan turda tetiklenir.
- `ultracode`, Claude Code tarafında workflow'ların açık ve modelin destekli olmasını gerektirir. Desteklenmezse Claude Code kendi uyarısını verir.
- Gömülü terminalde xterm.js screen-reader modu etkin değil.

## Yapı

```text
src/                        arayüz (vanilla JS + xterm.js)
src-tauri/src/pty.rs        PTY ve `ollama launch claude` süreci
src-tauri/src/sessions.rs   ~/.claude/projects okuma
src-tauri/src/models.rs     Ollama Cloud model listesi
src-tauri/src/store.rs      workspace/tercih kalıcılığı
```

## Lisans

MIT

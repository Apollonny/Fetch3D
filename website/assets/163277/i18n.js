(() => {
  const KEY = 'iv-lang';
  const origText = new WeakMap();
  const origPlaceholder = new WeakMap();
  const origTitle = document.title;
  const reduce = matchMedia('(prefers-reduced-motion: reduce)');

  const TR = {
  "Home": "Ana Sayfa",
  "Platforms": "Platformlar",
  "Reviews": "Yorumlar",
  "Status": "Durum",
  "FAQ": "SSS",
  "Community": "Topluluk",
  "Download": "İndir",
  "Download v1.0.10": "v1.0.10 İndir",
  "Get Fetch3D": "Fetch3D'yi İndir",
  "Join Discord": "Discord'a Katıl",
  "Join": "Katıl",
  "Free": "Ücretsiz",
  "Legal": "Yasal",
  "Terms of Service": "Kullanım Koşulları",
  "Privacy Policy": "Gizlilik Politikası",
  "Not affiliated with Sketchfab, CGTrader, or Epic Games / Fab.": "Sketchfab, CGTrader veya Epic Games / Fab ile bağlantılı değildir.",
  "Menu": "Menü",
  "Sketchfab Pipeline": "Sketchfab Hattı",
  "CGTrader Pipeline": "CGTrader Hattı",
  "Fab Pipeline": "Fab Hattı",
  "Back to platforms": "Platformlara dön",
  "Fetch any 3D model.": "Her 3D modeli al.",
  "Keep every detail.": "Her detayı koru.",
  "Browse and fetch from 8,000,000+ 3D models across Sketchfab, CGTrader, and Fab into clean glTF, GLB, and Blender files — completely free and local.": "Sketchfab, CGTrader ve Fab'daki 8.000.000+ 3D modeli gez ve temiz glTF, GLB ile Blender dosyalarına dönüştür — tamamen ücretsiz ve yerel.",
  "3D Models available": "Mevcut 3D model",
  "MCP Agent tools": "MCP ajan aracı",
  "Local & free": "Yerel ve ücretsiz",
  "8,000,000+ 3D models": "8.000.000+ 3D model",
  "Access 8,000,000+ models locally with bundled Node.js, osgconv, and VC++ runtimes. No account required.": "Gömülü Node.js, osgconv ve VC++ ile 8.000.000+ modele yerel eriş. Hesap gerekmez.",
  "Browse, preview, queue, and export 8,000,000+ Sketchfab, CGTrader, and Fab models locally — zero paid plans.": "8.000.000+ Sketchfab, CGTrader ve Fab modelini yerel olarak gez, önizle, sıraya al ve dışa aktar — sıfır ücret.",
  "Explore Platforms": "Platformları İncele",
  "100% Free & Local": "%100 Ücretsiz ve Yerel",
  "No account, no subscriptions, no paid tiers. One self-contained Windows installer.": "Hesap yok, abonelik yok, ücretli plan yok. Tek paket Windows kurulumu.",
  "Pricing": "Fiyat",
  "Zero cost": "Tamamen ücretsiz",
  "3D Platforms": "3D Platform",
  "Sketchfab · CGTrader · Fab": "Sketchfab · CGTrader · Fab",
  "MCP Tools": "MCP Aracı",
  "AI agent ready": "Yapay zeka uyumlu",
  "Self-contained": "Bağımsız kurulum",
  "Bundled runtime": "Gömülü çalışma zamanı",
  "Local execution": "Yerel çalışma",
  "No cloud uploads": "Buluta yükleme yok",
  "Active release": "Güncel sürüm",
  "Zero-setup Windows installer: bundled Node.js, osgconv & VC++ runtimes": "Ek kurulum gerektirmeyen Windows paketi: gömülü Node.js, osgconv ve VC++",
  "Install one MSI and start fetching immediately. Optional Blender link enables automatic .blend export.": "Tek bir MSI kur ve hemen başla. İsteğe bağlı Blender bağlantısı otomatik .blend çıktısı üretir.",
  "Outputs & engine": "Çıktılar ve motor",
  "3D files": "3D dosyaları",
  "Blender support": "Blender desteği",
  "Detailed textures": "Ayrıntılı dokular",
  "Animations included": "Animasyonlar dahil",
  "Built-in tools": "Yerleşik araçlar",
  "3D Models": "3D Modeller",
  "Download clean 3D models straight from Sketchfab, CGTrader, and Fab — ready to drop into your favorite app or game engine.": "Sketchfab, CGTrader ve Fab’daki 3D modelleri temiz bir şekilde indirin — doğrudan kullandığınız programa veya oyun motoruna atın.",
  "Clean, error-free 3D geometry": "Temiz ve hatasız 3D modeller",
  "Automatically upright and properly scaled": "Otomatik doğru yön ve ölçek",
  "Works right away in Blender, Unity & Unreal": "Blender, Unity ve Unreal ile uyumlu",
  "Exports as glTF, GLB & .blend": "glTF, GLB ve .blend olarak kaydeder",
  "Supported on": "Desteklenen siteler",
  "Textures & Colors": "Dokular ve Renkler",
  "Every model keeps its original look, crisp high-resolution textures, shine, and lighting details — no flat grey surfaces.": "Modeller orijinal görüntüsünü, yüksek çözünürlüklü dokularını, parlaklığını ve ışık detaylarını korur — gri yüzey sorunları yok.",
  "Sharp HD & 4K textures saved automatically": "Keskin HD ve 4K dokular otomatik iner",
  "Original colors, metal & glossy finishes kept": "Orijinal renk, metal ve parlaklık korunur",
  "Clear glass, hair & transparent details": "Şeffaf cam, saç ve ince detaylar net kalır",
  "Glow effects preserved naturally": "Parlayan yüzeyler doğal görünür",
  "Quality": "Kalite",
  "2K / 4K · HD PNG": "2K / 4K · HD PNG",
  "Rigs & Motion": "Hareket ve İskelet",
  "Characters and creatures come with their skeletons and movements intact, so you can animate or pose them right away.": "Karakterler ve canlılar iskelet ve hareketleriyle birlikte gelir; hemen poz verebilir veya animasyona başlayabilirsiniz.",
  "Ready-to-pose character skeletons": "Poz vermeye hazır karakter iskeletleri",
  "Includes all available animation clips": "Mevcut tüm animasyonlar dahil",
  "Smooth, glitch-free movement data": "Akıcı ve bozulmayan hareketler",
  "No messy duplicate parts": "Gereksiz parçalar temizlenir",
  "Ready for": "Hazır",
  "Posing · Animation": "Poz · Animasyon",
  "Operational": "Aktif",
  "Output formats": "Çıktı formatları",
  "Explore Sketchfab": "Sketchfab'ı İncele",
  "Explore CGTrader": "CGTrader'ı İncele",
  "Explore Fab": "Fab'ı İncele",
  "Decrypts .binz and .osgjs scenes, unscrambles textures in parallel, and rebuilds exact PBR materials.": ".binz ve .osgjs sahnelerini çözer, dokuları paralel olarak düzeltir ve PBR materyallerini birebir yeniden kurar.",
  "Fetches Marmoset .mview archives via a stealth WebView2 session with smart WAF recovery and fast conversion.": "Akıllı WAF kurtarmalı gizli WebView2 oturumuyla Marmoset .mview arşivlerini indirir ve hızla dönüştürür.",
  "Captures WebGL2 preview scenes headless with multi-pass PBR merging, skeletal rigs, and auto-orientation.": "WebGL2 önizleme sahnelerini başsız yakalar; çoklu geçiş PBR birleştirme, iskelet rig ve otomatik yön algılama sunar.",
  "Parallel texture unscrambling": "Paralel doku çözme",
  "TRIANGLE_STRIP cleanup & GLB packing": "TRIANGLE_STRIP temizliği ve GLB paketleme",
  "Built-in search & live 3D preview": "Yerleşik arama ve canlı 3D önizleme",
  "Stealth WebView2 & warm cookie jar": "Gizli WebView2 ve sıcak çerez oturumu",
  "Smart WAF & empty-HTML recovery": "Akıllı WAF ve boş HTML kurtarma",
  "Bundled .mview to GLB converter": "Gömülü .mview -> GLB dönüştürücü",
  "Store filter for 3D-viewer models only": "Yalnızca 3D önizlemeli modeller filtresi",
  "Headless WebGL2 preview capture": "Başsız WebGL2 önizleme yakalama",
  "Multi-pass PBR & emissive fidelity": "Çoklu geçiş PBR ve emissive doğruluğu",
  "Skeletal rigs & animation clips": "İskelet rigleri ve animasyon klipleri",
  "Universal Z-up / Y-up auto-detection": "Evrensel Z-up / Y-up otomatik yön algılama",
  "Why builders pick": "Geliştiriciler neden",
  "Compare one unified desktop workflow against fragile manual scripts.": "Tek bir masaüstü iş akışını dağınık manuel scriptlerle karşılaştır.",
  "Feature": "Özellik",
  "Manual scripts": "Manuel scriptler",
  "Paid plans": "Ücretli planlar",
  "None (100% free)": "Yok (%100 ücretsiz)",
  "Often paywalled": "Çoğu ücretli",
  "Setup time": "Kurulum süresi",
  "1 MSI installer": "1 MSI kurulumu",
  "Node + OSG + patches": "Node + OSG + yamalar",
  "Single-site tools": "Tek siteli araçlar",
  "Texture unscrambling": "Doku çözme",
  "Automatic & parallel": "Otomatik ve paralel",
  "Manual fixes": "Manuel düzeltme",
  "Material fidelity": "Materyal doğruluğu",
  "Exact PBR bindings": "Birebir PBR bağlantısı",
  "Broken / white meshes": "Bozuk / beyaz modeller",
  "Live 3D preview": "Canlı 3D önizleme",
  "Built-in Store & viewer": "Yerleşik mağaza ve görüntüleyici",
  "Browser tab hopping": "Sekme sekme gezme",
  "Cancel safety": "İptal güvenliği",
  "Instant kill + cleanup": "Anında durdur + temizlik",
  "Leftover temp files": "Artık geçici dosyalar",
  "AI agent control": "Yapay zeka kontrolü",
  "Built-in (19 tools)": "Yerleşik (19 araç)",
  "Not available": "Yok",
  "Data sent to us": "Bize gönderilen veri",
  "None (100% local)": "Yok (%100 yerel)",
  "Cloud uploads": "Bulut yüklemesi",
  "Trusted by": "3D sanatçılarının",
  "3D creators": "güvendiği araç",
  "Feedback from artists, indie devs, and technical artists using Fetch3D daily.": "Fetch3D'yi her gün kullanan sanatçılar, bağımsız geliştiriciler ve teknik sanatçılardan yorumlar.",
  "Community feedback": "Topluluk yorumları",
  "3D Artist": "3D Sanatçısı",
  "Game Dev": "Oyun Geliştirici",
  "Tech Artist": "Teknik Sanatçı",
  "Environment Artist": "Çevre Sanatçısı",
  "Character Artist": "Karakter Sanatçısı",
  "Indie Dev": "Bağımsız Geliştirici",
  "Technical Artist": "Teknik Sanatçı",
  "XR Dev": "XR Geliştirici",
  "Modder": "Mod Geliştirici",
  "ArchViz": "Mimari Görselleştirme",
  "Store": "Mağaza",
  "Queue": "Sıra",
  "Share feedback on Discord": "Discord'da yorum paylaş",
  "Live feedback by": "Gerçek kullanıcılardan",
  "real creators": "yorumlar",
  "Dropped a complex Sketchfab sci-fi bust in and got a clean glTF plus .blend with every normal and roughness map wired properly. Zero manual unscrambling.": "Karmaşık bir Sketchfab bilim-kurgu büstünü attım; tüm normal ve roughness haritaları bağlı tertemiz glTF ve .blend aldım. Manuel uğraş sıfır.",
  "The Z-up auto-orientation fix on Fab props saved me from rotating every single asset in Blender. Barrels and crates import upright on the first try.": "Fab objelerindeki otomatik Z-up yön düzeltmesi beni Blender'da tek tek döndürmekten kurtardı. Variller ve sandıklar ilk seferde dik geliyor.",
  "CGTrader .mview recovery used to trip on WAF checks constantly in old scripts. Fetch3D handles the WebView2 cookies smoothly and finishes cleanly.": "Eski scriptlerde CGTrader .mview sürekli WAF engeline takılırdı. Fetch3D WebView2 çerezlerini sorunsuz yönetip tertemiz bitiriyor.",
  "Captured a rigged creature from Fab with clean solid PBR materials instead of a grey untextured mesh. No duplicate stacked geometry either.": "Fab'dan rigli bir yaratığı gri boş mesh yerine temiz PBR materyalleriyle yakaladı. Üst üste binen çift geometri de yok.",
  "The built-in Store browser with the 3D preview filter alone is worth installing it. No more opening 20 dead browser tabs with no viewer.": "Yalnızca 3D önizleme filtreli yerleşik mağaza tarayıcısı bile kurmaya değer. Görüntüleyicisi olmayan 20 boş sekme açmak bitti.",
  "Parallel texture unscrambling chewed through 22 high-res 4K maps in seconds. Output opened right in Blender 5.3 with zero missing image links.": "Paralel doku çözme 22 adet 4K dokuyu saniyeler içinde bitirdi. Çıktı Blender 5.3'te eksik görsel olmadan açıldı.",
  "Wired Fetch3D into my AI workflow via the built-in MCP server. Searching, comparing previews, and batch-exporting GLBs from chat feels unreal.": "Fetch3D'yi yerleşik MCP sunucusuyla yapay zeka iş akışıma bağladım. Sohbetten arama, karşılaştırma ve toplu GLB dışa aktarma inanılmaz.",
  "One free MSI installer with Node and osgconv already bundled. Installed on a fresh Windows 11 laptop and downloaded my first model in two minutes.": "Node ve osgconv gömülü tek bir ücretsiz MSI paketi. Sıfır Windows 11 laptopa kurdum ve iki dakikada ilk modelimi indirdim.",
  "Love that clicking + Queue in the Store stacks models cleanly while another download is running, and cancelling wipes the half-done folder automatically.": "İndirme sürerken mağazadan + Sıra diyerek modelleri kuyruğa almak ve iptalde yarım klasörün otomatik silinmesi harika.",
  "TRIANGLE_STRIP cleanup dropped thousands of degenerate tris automatically and packed a clean, lightweight GLB ready for Godot.": "TRIANGLE_STRIP temizliği binlerce gereksiz üçgeni otomatik silip Godot'a hazır hafif bir GLB paketledi.",
  "Even the Mayan chest emissive sparkles came through clean without blowing out into white cards. Huge improvement over manual rips.": "Maya sandığındaki emissive parlamalar bile beyaz kartlara patlamadan tertemiz geldi. Manuel yöntemlere göre dev fark.",
  "No subscription, no account wall, no weird token packs. Just a fast local Windows app that respects my disk and workflow.": "Abonelik yok, üyelik zorunluluğu yok, saçma jeton paketleri yok. İş akışına saygı duyan hızlı bir yerel Windows uygulaması.",
  "The live embedded 3D viewer lets me inspect topology and angles before bothering to pull a 50 MB archive. Saves a ton of time.": "Canlı gömülü 3D görüntüleyici 50 MB arşiv indirmeden önce topolojiyi ve açıları incelememi sağlıyor. Büyük zaman tasarrufu.",
  "Full-rig bone hashing eliminated the crazy stretching I used to hit on animated assets. Rest pose and clips open cleanly in Blender.": "Tam rig kemik hash'i animasyonlu modellerde yaşadığım bozulmaları bitirdi. Dinlenme pozu ve klipler Blender'da temiz açılıyor.",
  "Having Sketchfab, CGTrader, and Fab under one unified dark UI with instant URL queueing beats juggling three separate CLI repos.": "Sketchfab, CGTrader ve Fab'ı tek koyu arayüzde URL sırasıyla kullanmak üç ayrı CLI deposuyla uğraşmaktan kat kat iyi.",
  "Scrolling auto-loads way more models cleanly now with clean image-first cards. Looks sharp and responds instantly.": "Aşağı kaydırdıkça otomatik daha fazla model yükleniyor, görsel odaklı kartlar çok şık ve anında tepki veriyor.",
  "19 MCP tools out of the box—detect_tools, inspect_model, export_model_format—everything an agent needs to manage local assets safely.": "Kutudan çıktığı gibi 19 MCP aracı — detect_tools, inspect_model, export_model_format — bir ajanın ihtiyaç duyduğu her şey var.",
  "Vertex-colored foliage props actually keep their orange and green gradients now instead of turning flat white. Nice attention to detail.": "Vertex renkli bitki modelleri artık düz beyaza dönmek yerine turuncu ve yeşil geçişlerini koruyor. Detaylara özen harika.",
  "Safe cancel kills the whole converter tree right away—no stuck node.exe hanging in Task Manager eating RAM.": "Güvenli iptal tüm dönüştürücü sürecini anında kapatıyor; Görev Yöneticisi'nde takılı kalan node.exe yok.",
  "Z-up auto-orientation imports every prop upright on the first try.": "Z-up otomatik yön algılama her objeyi ilk seferde dik getiriyor.",
  "CGTrader .mview recovery used to trip on WAF checks constantly in old scripts. Fetch3D handles the WebView2 cookies smoothly and pulls full geometry, normals, and roughness maps without a single manual retry.": "Eski scriptlerde CGTrader .mview sürekli WAF engeline takılırdı. Fetch3D WebView2 çerezlerini sorunsuz yönetip geometri, normal ve roughness haritalarını tek seferde alıyor.",
  "Solid PBR materials instead of grey meshes. Zero duplicate geometry.": "Gri mesh yerine temiz PBR materyalleri. Çift geometri sıfır.",
  "The built-in Store 3D-preview filter alone saves so much time. No more opening 20 dead browser tabs only to realize there is no downloadable viewer.": "Yerleşik mağaza 3D önizleme filtresi tek başına çok zaman kurtarıyor. Görüntüleyicisi olmayan 20 boş sekme açmak bitti.",
  "22 4K textures unscrambled in seconds.": "22 adet 4K doku saniyeler içinde çözüldü.",
  "Wired Fetch3D into my AI workflow via the built-in MCP server. Searching, comparing previews, inspecting rigs, and batch-exporting GLBs straight from chat feels effortless—especially for quick prototyping.": "Fetch3D'yi yerleşik MCP sunucusuyla yapay zeka iş akışıma bağladım. Sohbetten arama, karşılaştırma, rig inceleme ve toplu GLB dışa aktarma özellikle hızlı prototiplemede çok rahat.",
  "One free MSI with Node and osgconv bundled. Running in 2 minutes.": "Node ve osgconv gömülü tek ücretsiz MSI. 2 dakikada çalıştı.",
  "+ Queue stacks models cleanly while another download runs.": "İndirme sürerken + Sıra modelleri düzenli kuyruğa alıyor.",
  "TRIANGLE_STRIP cleanup dropped thousands of degenerate tris automatically and packed a clean, lightweight GLB ready for Godot. Dropped right into my scene with zero shader fixes needed.": "TRIANGLE_STRIP temizliği binlerce gereksiz üçgeni atıp Godot'a hazır hafif bir GLB üretti. Shader düzeltmeden sahneme girdi.",
  "Emissive sparkles came through clean without white glare.": "Emissive parlamalar beyaz patlama olmadan temiz geldi.",
  "Metallic & roughness came out 1:1 with the viewer.": "Metallic ve roughness önizlemeyle birebir aynı çıktı.",
  "Auto .blend export right after GLB packing is genuinely addictive—I stopped dragging files into Blender manually every time I test a new prop or character silhouette.": "GLB paketlemeden hemen sonra otomatik .blend çıkması müthiş kolaylık; her model denemesinde Blender'a manuel sürüklemeyi bıraktım.",
  "Clean emissive maps, zero blown glare.": "Temiz emissive haritalar, beyaz parlama yok.",
  "Grabbed a rigged animal preview and the entire bone hierarchy opened cleanly with the rest pose intact inside Blender 5.3. No twisted roots or exploded frame data.": "Rigli hayvan önizlemesinde tüm kemik hiyerarşisi Blender 5.3'te dinlenme pozu bozulmadan temiz açıldı. Dönük kök veya patlayan kare yok.",
  "3D-preview filter finds real .mview models fast.": "3D önizleme filtresi gerçek .mview modellerini hızla buluyor.",
  "Queued 8 props and blocked out my level while Fetch3D worked.": "8 objeyi sıraya attım, Fetch3D indirirken ben bölümü kurdum.",
  "Auto-loading image-first Store cards are super snappy.": "Otomatik yüklenen görsel odaklı mağaza kartları çok akıcı.",
  "Fixed the normal-map flips I used to fight constantly.": "Sürekli uğraştığım normal-map tersliklerini çözdü.",
  "All 4K normal, albedo, and packed ORM textures stayed sharp and properly linked with zero missing pink materials when opened in Blender.": "Tüm 4K normal, albedo ve ORM dokuları net ve bağlı geldi; Blender'da eksik pembe materyal sıfır.",
  "Cancel kills the whole node tree and deletes partial folders.": "İptal tüm node sürecini kapatıp yarım klasörleri siliyor.",
  "Clean folder structure, crisp thumbnail saved alongside glTF, GLB, and .blend. Super easy to drop straight into my asset library.": "Temiz klasör yapısı; glTF, GLB ve .blend yanında net küçük resim. Doğrudan asset kütüphaneme atması çok kolay.",
  "Unscrambled a multi-material mecha pack in under 15 seconds. Metallic and roughness channels came through identically to the web preview.": "Çok materyalli mecha paketini 15 saniyede çözdü. Metallic ve roughness kanalları web önizlemesiyle birebir aynı geldi.",
  "Having .blend generated right after the GLB pack saves me five minutes of manual imports per asset.": "GLB paketinin hemen ardından .blend üretilmesi her modelde beş dakikalık manuel içe aktarma süresinden kurtarıyor.",
  "Emissive runes on a dungeon prop finally imported cleanly with zero blown-out white glare. Big upgrade for VFX lookdev.": "Zindan objesindeki ışıklı rünler sonunda beyaz parlamaya patlamadan temiz geldi. VFX lookdev için büyük gelişme.",
  "Grabbed a rigged animal preview and the bone hierarchy opened cleanly with rest pose intact in Blender 5.3.": "Rigli bir hayvan önizlemesini aldım; kemik hiyerarşisi Blender 5.3'te dinlenme pozu korunarak temiz açıldı.",
  "No more manually clicking through Marmoset pages. The Store 3D-preview filter finds clean downloadable .mview assets right away.": "Marmoset sayfalarını tek tek gezme derdi bitti. Mağaza 3D önizleme filtresi indirilebilir .mview modellerini anında buluyor.",
  "Dropped 8 environment props into the URL queue and let Fetch3D work through them cleanly while I blocked out the level.": "URL sırasına 8 çevre objesi attım; ben bölümü kurarken Fetch3D hepsini sırayla tertemiz indirdi.",
  "Auto-loading image-first cards in the built-in Store browser make scouting foliage and modular props super fast.": "Yerleşik mağazada kaydırdıkça otomatik yüklenen görsel kartlar bitki ve modüler obje aramayı çok hızlandırıyor.",
  "Universal Z-up vs Y-up detection works reliably on props and vehicles—far less axis cleanup inside Unreal.": "Evrensel Z-up / Y-up algılama obje ve araçlarda çok tutarlı çalışıyor; Unreal'da çok daha az eksen düzeltmesi gerekiyor.",
  "Authoritative material binding fixed the normal-map flips I used to fight constantly with raw OSGJS rips.": "Doğrulanmış materyal eşleştirme ham OSGJS çıktılarında uğraştığım normal-map hatalarını tamamen çözdü.",
  "All 4K normal, albedo, and packed ORM textures stayed sharp and properly linked—zero pink missing-texture materials.": "Tüm 4K normal, albedo ve ORM dokuları net ve doğru bağlı geldi — eksik pembe materyal sıfır.",
  "Cancelling a huge archive kills the whole node subprocess tree cleanly and removes the partial folder immediately.": "Büyük bir arşivi iptal ettiğimde tüm node alt süreçleri anında kapanıyor ve yarım klasör hemen siliniyor.",
  "Duplicate-mesh deduplication cut the exported fox rig size cleanly in half with zero stacked geometry left behind.": "Çift mesh tekilleştirme tilki rig dosyasının boyutunu yarı yarıya düşürdü ve üst üste binen geometri kalmadı.",
  "Lightweight, self-contained GLB outputs drop straight into Three.js and Godot without any extra compression scripts.": "Hafif ve bağımsız GLB çıktıları ek sıkıştırma scriptine gerek kalmadan Three.js ve Godot'a doğrudan giriyor.",
  "Everything runs locally on my PC with zero login or subscription walls. Best free utility in my asset pipeline.": "Her şey giriş veya abonelik olmadan bilgisayarımda yerel çalışıyor. İş akışımdaki en iyi ücretsiz araç.",
  "Checking live 3D angles inside the app before committing to a large .mview download keeps my drive tidy.": "Büyük bir .mview indirmeden önce uygulama içinde canlı 3D açılara bakmak diskimi düzenli tutuyor.",
  "Solid-color PBR materials on stylized low-poly assets finally come through with their exact original colors.": "Stilize low-poly modellerdeki düz renkli PBR materyalleri sonunda orijinal renkleriyle eksiksiz geliyor.",
  "My agent calls search_fab, compare_models, and download_model directly through the built-in MCP bridge—huge time saver.": "Ajanım yerleşik MCP köprüsü üzerinden doğrudan search_fab, compare_models ve download_model çağırıyor — büyük zaman tasarrufu.",
  "Sanitizing NaN vertices and degenerate triangle strips automatically means clean meshes ready for LOD generation.": "NaN vertex ve bozuk üçgen şeritlerinin otomatik temizlenmesi LOD üretimine hazır temiz mesh sağlıyor.",
  "Having 19 MCP tools built straight into a free Windows desktop app is wild. Smooth workflow end to end.": "Ücretsiz bir Windows masaüstü uygulamasında doğrudan 19 MCP aracı gelmesi harika. Baştan sona akıcı iş akışı.",
  "Bundled Node.js and osgconv inside one MSI meant zero PATH headaches when I moved to my new workstation.": "Tek MSI içinde gömülü Node.js ve osgconv olması yeni bilgisayara geçerken PATH derdini sıfırladı.",
  "Stealth WebView2 cookie handling recovers gracefully from transient WAF shells that used to break every other tool.": "Gizli WebView2 çerez yönetimi diğer araçları bozan geçici WAF sayfalarını sorunsuz atlatıyor.",
  "Transparent sparkles and layered glass effects came through accurately after the multi-pass PBR merge update.": "Çoklu geçiş PBR birleştirme güncellemesinden sonra saydam parıltılar ve katmanlı cam efektleri doğru geldi.",
  "Queued assets straight from the Store while another download finished—zero restarts, zero stuck downloads.": "Bir indirme sürerken mağazadan doğrudan yeni modelleri sıraya aldım — yeniden başlatma veya takılma sıfır.",
  "Full-rig bone slot hashing completely eliminated frame warping on my animated character imports.": "Tam rig kemik slot hash doğrulaması animasyonlu karakterlerdeki kare bozulmalarını tamamen bitirdi.",
  "Browsing across 8,000,000+ models from all three hubs inside one fast dark app beats jumping between sites.": "Üç platformdaki 8.000.000+ modeli tek bir hızlı koyu uygulamada gezmek siteler arası atlamaktan kat kat iyi.",
  "Vertex colors on trees and foliage keep their real gradients now instead of coming out washed-out white.": "Ağaç ve bitkilerdeki vertex renkleri artık soluk beyaz çıkmak yerine gerçek geçişlerini koruyor.",
  "Three pipelines.": "Üç güçlü hat.",
  "One free app.": "Tek ücretsiz uygulama.",
  "Browse, preview, queue, and export Sketchfab, CGTrader, and Fab models locally — zero paid plans.": "Sketchfab, CGTrader ve Fab modellerini yerel olarak gez, önizle, sıraya al ve dışa aktar — sıfır ücret.",
  "From URL to Blender in": "URL'den Blender'a",
  "three steps": "üç adımda",
  "Install once, then pull clean 3D assets whenever you need them.": "Bir kez kur, istediğin zaman temiz 3D modeller indir.",
  "Browse or paste URL": "Gez veya URL yapıştır",
  "Use the built-in Store with 3D-preview filters or drop Sketchfab, CGTrader, and Fab links straight into the queue.": "3D önizleme filtreli yerleşik mağazayı kullan veya Sketchfab, CGTrader ve Fab linklerini doğrudan sıraya ekle.",
  "Decrypt & reconstruct": "Çöz ve yeniden oluştur",
  "Fetch3D handles WAF cookies, parallel texture unscrambling, PBR bindings, rig hashing, and orientation automatically.": "Fetch3D WAF çerezlerini, paralel doku çözmeyi, PBR bağlantılarını, rig doğrulamayı ve yön algılamayı otomatik yapar.",
  "Export clean assets": "Temiz çıktı al",
  "Receive glTF 2.0, packed GLB, thumbnail, and optional Blender .blend files in a tidy local folder.": "Düzenli yerel klasöründe glTF 2.0, paketli GLB, küçük resim ve isteğe bağlı Blender .blend dosyalarını al.",
  "Download Fetch3D": "Fetch3D'yi İndir",
  "Pipeline": "Sistem",
  "status": "durumu",
  "Current operational status of Fetch3D’s three download pipelines, Store browser, and exporters.": "Fetch3D'nin üç indirme hattı, mağaza tarayıcısı ve dışa aktarıcılarının güncel durumu.",
  "Current Status": "Güncel Durum",
  "All pipelines running normally on": "Tüm hatlar şu sürümde normal çalışıyor:",
  "All pipelines running normally on v1.0.10": "Tüm hatlar v1.0.10 sürümünde normal çalışıyor",
  "MVIEW · Stealth": "MVIEW · Gizli",
  "WebGL2 · Rigged": "WebGL2 · Rigli",
  "Fetch3D downloads viewer geometry, decrypts .binz archives with the cached WASM decoder, unscrambles textures across parallel workers, converts OSGJS geometry through the bundled OpenSceneGraph converter, and applies authoritative material bindings before packing glTF, GLB, and optional Blender .blend files.": "Fetch3D görüntüleyici geometrisini indirir, .binz arşivlerini önbellekteki WASM çözücüyle açar, dokuları paralel olarak düzeltir, OSGJS geometrisini gömülü OpenSceneGraph dönüştürücüyle işler ve glTF, GLB ile isteğe bağlı Blender .blend çıktısı üretmeden önce doğrulanmış materyal bağlantılarını uygular.",
  "Fetch3D pairs a warm cookie jar with an embedded WebView2 fallback to browse CGTrader listings, verify full HTML integrity against transient WAF shells, pull Marmoset .mview archives directly, and convert them through the bundled Node.js runtime into clean GLB, glTF, and optional Blender .blend scenes.": "Fetch3D; CGTrader listelemelerini gezmek, geçici WAF sayfalarına karşı HTML bütünlüğünü doğrulamak, Marmoset .mview arşivlerini doğrudan indirmek ve gömülü Node.js çalışma zamanıyla temiz GLB, glTF ve isteğe bağlı Blender .blend sahnelerine dönüştürmek için sıcak çerez havuzunu gömülü WebView2 ile birleştirir.",
  "Fetch3D inspects Fab listings and preview manifests, downloads textures and material definitions, runs a headless WebGL2 capture pass, merges PBR draw passes cleanly, sanitizes geometry, detects Z-up versus Y-up orientation automatically, and exports clean glTF, GLB, and optional Blender .blend files with rigs and animations.": "Fetch3D; Fab listelerini ve önizleme manifestolarını inceler, doku ve materyal tanımlarını indirir, başsız WebGL2 yakalama çalıştırır, PBR geçişlerini birleştirir, geometriyi temizler, Z-up / Y-up yönünü otomatik algılar ve rig ile animasyonlarıyla temiz glTF, GLB ve isteğe bağlı Blender .blend dosyaları üretir.",
  "Bundled osgconv": "Gömülü osgconv",
  "Parallel unscramble": "Paralel çözme",
  "glTF, GLB, .blend": "glTF, GLB, .blend",
  "Embedded WebView2": "Gömülü WebView2",
  "Bundled Node v26": "Gömülü Node v26",
  "GLB, glTF, .blend": "GLB, glTF, .blend",
  "WebGL2 preview": "WebGL2 önizleme",
  "NaN-safe sanitized": "NaN-güvenli temizlik",
  "Auto Z-up / Y-up": "Otomatik Z-up / Y-up",
  "Full bone hash": "Tam kemik hash",
  "Automatic viewer metadata and texture manifest fetching": "Görüntüleyici meta verilerini ve doku manifestosunu otomatik alma",
  "Cached WASM decryption for file.binz, model_file.binz, and wireframes": "file.binz, model_file.binz ve wireframe dosyaları için önbellekli WASM çözme",
  "Multi-worker parallel texture downloads and unscrambling to PNG": "Çoklu iş parçacığıyla paralel doku indirme ve PNG olarak çözme",
  "Authoritative material channel binding across all glTF materials": "Tüm glTF materyallerinde doğrulanmış materyal kanal eşleştirme",
  "Automatic TRIANGLE_STRIP to TRIANGLES conversion dropping degenerates": "Bozuk üçgenleri atan otomatik TRIANGLE_STRIP -> TRIANGLES dönüşümü",
  "Self-contained GLB packing and optional Blender .blend export": "Bağımsız GLB paketleme ve isteğe bağlı Blender .blend çıktısı",
  "Direct HTTP requests reusing warm cookies with automatic browser fallback": "Otomatik tarayıcı yedeklemeli, sıcak çerez kullanan doğrudan HTTP istekleri",
  "URL-matched readiness probes avoiding stale previous-page captures": "Önceki sayfadan kalma okumaları önleyen URL eşleşmeli hazır olma kontrolü",
  "Intelligent WAF detection that ignores false positives on full listing pages": "Tam listeleme sayfalarındaki hatalı WAF alarmlarını eleyen akıllı algılama",
  "Marmoset .mview archive download with live speed and progress reporting": "Canlı hız ve ilerleme göstergeli Marmoset .mview arşiv indirme",
  "Zero-PATH conversion powered by the bundled portable Node.js runtime": "Gömülü taşınabilir Node.js ile PATH ayarı gerektirmeyen dönüşüm",
  "Safe partial-folder cleanup on cancel or failed download attempts": "İptal veya hatalı indirmelerde yarım klasörü güvenle temizleme",
  "Public listing and preview manifest inspection with texture set downloads": "Doku seti indirmeleriyle açık liste ve önizleme manifestosu inceleme",
  "Multi-pass primitive merging preserving blend modes and double-sided flags": "Blend modlarını ve çift taraflı ayarlarını koruyan çok geçişli birleştirme",
  "Vertex color COLOR_0 capture and solid-color PBR binding support": "Vertex rengi COLOR_0 yakalama ve düz renkli PBR materyal desteği",
  "Preserved emissive textures without unwanted white fallback glow": "İstenmeyen beyaz parlama olmadan korunan emissive dokuları",
  "Full-rig bone slot FNV hashing preventing skeletal frame stretching": "İskelet uzamasını önleyen tam rig kemik slot FNV hash doğrulaması",
  "Instant process-tree cancel and safe partial-directory cleanup": "Anında süreç ağacı iptali ve güvenli yarım klasör temizliği",
  "Everything runs locally on your PC using the bundled osgconv converter and VC++ runtime DLLs—no extra PATH setup or external scripts required.": "Her şey gömülü osgconv dönüştürücü ve VC++ DLL dosyalarıyla bilgisayarınızda yerel çalışır — ek PATH ayarı veya harici script gerekmez.",
  "Store browsing automatically applies the 3D-viewer filter so you only see downloadable Marmoset viewer models—never empty static listings.": "Mağaza taraması 3D görüntüleyici filtresini otomatik uygular; böylece yalnızca indirilebilir Marmoset modellerini görürsünüz.",
  "Note: draw-time texture UIDs are not exposed by Fab’s WebGL2 viewer, so untextured multi-material rigs or identical-size textures may occasionally need a quick slot swap in Blender.": "Not: Fab WebGL2 görüntüleyicisi çizim anındaki doku kimliklerini (UID) paylaşmadığı için, dokusuz çok materyalli rigler veya aynı boyuttaki dokular nadiren Blender’da hızlı bir slot değişimi gerektirebilir.",
  "Explore platforms": "Platformları incele",
  "Report an issue": "Sorun bildir",
  "Sketchfab Pipeline (.binz / .osgjs)": "Sketchfab Hattı (.binz / .osgjs)",
  "CGTrader Pipeline (.mview + WebView2)": "CGTrader Hattı (.mview + WebView2)",
  "Fab Pipeline (WebGL2 Capture)": "Fab Hattı (WebGL2 Yakalama)",
  "Built-in Store Browser (3D Preview Filter)": "Yerleşik Mağaza Tarayıcısı (3D Önizleme Filtresi)",
  "GLB Packer & Blender .blend Export": "GLB Paketleyici ve Blender .blend Çıktısı",
  "Questions,": "Sorular,",
  "answered": "yanıtlandı",
  "Everything to know before downloading Fetch3D. Need help? Ask on Discord.": "Fetch3D'yi indirmeden önce bilmen gereken her şey. Yardım mı lazım? Discord'dan sor.",
  "See all questions": "Tüm soruları gör",
  "Ask on Discord": "Discord'da Sor",
  "Is Fetch3D completely free?": "Fetch3D tamamen ücretsiz mi?",
  "Yes. Fetch3D has no paid tiers, no subscriptions, no license keys, and no account login. Download the Windows installer and use all three pipelines freely.": "Evet. Fetch3D’de ücretli plan, abonelik, lisans anahtarı veya giriş zorunluluğu yoktur. Windows kurulumunu indirip üç hattı da ücretsiz kullanabilirsiniz.",
  "Which 3D platforms are supported?": "Hangi 3D platformlar destekleniyor?",
  "Fetch3D supports Sketchfab (.binz/.osgjs), CGTrader (Marmoset .mview), and Fab (WebGL2 preview scenes) inside one unified desktop app and built-in Store browser.": "Fetch3D tek bir masaüstü uygulama ve yerleşik mağaza tarayıcısı içinde Sketchfab (.binz/.osgjs), CGTrader (Marmoset .mview) ve Fab (WebGL2 önizleme sahneleri) destekler.",
  "What file formats does Fetch3D export?": "Fetch3D hangi dosya formatlarını dışa aktarır?",
  "Every pipeline outputs glTF 2.0 and packed GLB files automatically. With Blender connected in Settings, Fetch3D also produces ready-to-open .blend files.": "Her hat otomatik olarak glTF 2.0 ve paketli GLB üretir. Ayarlardan Blender bağlandığında açılmaya hazır .blend dosyaları da oluşturur.",
  "Do I need to install Node.js or osgconv separately?": "Node.js veya osgconv ayrı olarak kurmam gerekir mi?",
  "No. The Windows MSI installer bundles portable Node.js, OpenSceneGraph (osgconv), and the required VC++ runtime DLLs so Fetch3D works out of the box with zero PATH setup.": "Hayır. Windows MSI kurulumu taşınabilir Node.js, OpenSceneGraph (osgconv) ve gerekli VC++ DLL dosyalarını içerir; PATH ayarı gerekmeden çalışır.",
  "Is Blender required?": "Blender zorunlu mu?",
  "Blender is optional. glTF and GLB exports work without Blender. If you want .blend files generated automatically after each download, just point Fetch3D to your Blender executable.": "Hayır, isteğe bağlıdır. glTF ve GLB çıktıları Blender olmadan da üretilir. Otomatik .blend çıktısı için ayarlardan Blender yolunu göstermeniz yeterlidir.",
  "Does Fetch3D include a built-in Store browser?": "Fetch3D yerleşik bir mağaza tarayıcısı içeriyor mu?",
  "Yes. You can browse models across Sketchfab, CGTrader, and Fab without typing a search query, filter strictly for 3D-previewable assets, preview them live, and queue downloads directly.": "Evet. Kelime aramadan Sketchfab, CGTrader ve Fab modellerini gezebilir, yalnızca 3D önizlemeli olanları filtreleyebilir, canlı inceleyip doğrudan sıraya alabilirsiniz.",
  "What happens if I cancel a download midway?": "İndirmeyi ortasında iptal edersem ne olur?",
  "Cancelling terminates the active subprocess tree immediately and safely deletes the newly created partial model folder, leaving your library clean.": "İptal işlemi aktif alt süreçleri anında sonlandırır ve yarım oluşan model klasörünü güvenle silerek kütüphanenizi temiz bırakır.",
  "How does the URL queue work?": "URL sırası nasıl çalışıyor?",
  "While a model is downloading, you can add URLs manually or click + Queue on Store cards. Fetch3D deduplicates entries and automatically starts the next item when the current job finishes.": "Bir model indirilirken manuel URL ekleyebilir veya mağaza kartlarından + Sıra diyebilirsiniz. Fetch3D mükerrer kayıtları eler ve iş bitince sıradakini otomatik başlatır.",
  "What is the built-in MCP server?": "Yerleşik MCP sunucusu nedir?",
  "Fetch3D ships with an MCP server exposing 19 tools—including search, grid browsing, model inspection, downloading, batch queueing, format export, and config management—so AI agents can automate your asset pipeline.": "Fetch3D; arama, görsel grid tarama, model inceleme, indirme, toplu kuyruk, format dışa aktarma ve ayar yönetimi dahil 19 araç sunan yerleşik bir MCP sunucusuyla gelir.",
  "Does Fetch3D support rigged and animated models?": "Riglenmiş ve animasyonlu modeller destekleniyor mu?",
  "Yes. Skeletal rigs, bone weights, and available animation clips are preserved on compatible Sketchfab and Fab previews, including full-rig bone hashing and NaN-safe geometry sanitization.": "Evet. Uyumlu Sketchfab ve Fab önizlemelerinde iskelet rigleri, kemik ağırlıkları ve mevcut animasyon klipleri tam rig kemik hash’i ve NaN-güvenli geometri temizliğiyle korunur.",
  "Why does CGTrader sometimes show WAF logs?": "CGTrader bazen neden WAF kaydı gösterir?",
  "CGTrader protects listing pages with AWS WAF checks. Fetch3D automatically switches between warm-cookie HTTP requests and its embedded WebView2 session with URL-matched retries to recover cleanly.": "CGTrader sayfalarını AWS WAF ile korur. Fetch3D sıcak çerezli HTTP istekleri ve gömülü WebView2 oturumu arasında URL doğrulamalı yeniden denemelerle otomatik geçiş yapar.",
  "Are my files or data uploaded anywhere?": "Dosyalarım veya verilerim bir yere yükleniyor mu?",
  "No. Fetch3D runs locally on your PC. Config files, cached decoders, and downloaded 3D models stay strictly in your local folders with no Fetch3D cloud account or telemetry.": "Hayır. Fetch3D tamamen bilgisayarınızda yerel çalışır. Ayar dosyaları, önbellek ve indirilen 3D modeller yerel klasörlerinizde kalır; bulut hesabı veya telemetri yoktur.",
  "Which Windows versions are supported?": "Hangi Windows sürümleri destekleniyor?",
  "Windows 10 and Windows 11 (64-bit). The installer checks for Microsoft Edge WebView2 Runtime and installs it automatically only if missing.": "Windows 10 ve Windows 11 (64-bit). Kurulum aracı WebView2 çalışma zamanını kontrol eder ve yalnızca eksikse otomatik kurar.",
  "Can I keep my downloaded library organized?": "İndirilen kütüphanem düzenli kalıyor mu?",
  "Yes. Each model gets its own folder containing its thumbnail, source metadata, textures, and exported glTF, GLB, and optional .blend files inside your chosen output directory.": "Evet. Her model seçtiğiniz çıktı dizininde kendi klasörüne; küçük resmi, meta verisi, dokuları, glTF, GLB ve isteğe bağlı .blend dosyalarıyla kaydedilir.",
  "Source format": "Kaynak format",
  "Converter": "Dönüştürücü",
  "Textures": "Dokular",
  "Exports": "Çıktılar",
  "Session layer": "Oturum katmanı",
  "Geometry": "Geometri",
  "Orientation": "Yön algılama",
  "How this pipeline works": "Bu hat nasıl çalışır",
  "Runtime & notes": "Çalışma zamanı ve notlar",
  "Included in Fetch3D": "Fetch3D'de dahil",
  "Ready to fetch": "3D modellerini",
  "cleaner 3D assets?": "temiz almaya hazır mısın?",
  "Free Windows installer with bundled Node.js, osgconv, and VC++ runtimes. No account required.": "Gömülü Node.js, osgconv ve VC++ çalışma zamanlarıyla ücretsiz Windows kurulumu. Hesap gerekmez.",
  "Free desktop hub for Sketchfab, CGTrader, and Fab models. Local PBR reconstruction, glTF/GLB/.blend export, and built-in MCP server.": "Sketchfab, CGTrader ve Fab modelleri için ücretsiz masaüstü araç. Yerel PBR oluşturma, glTF/GLB/.blend çıktısı ve yerleşik MCP sunucusu.",
  "Windows 10/11 x64": "Windows 10/11 x64",
  "No Paid Plans": "Ücretli Plan Yok",
  "Explore": "Keşfet",
  "No cart": "Sepet",
  "needed": "gerekmiyor",
  "Fetch3D is 100% free. There are no paid tiers, subscriptions, or checkout flows.": "Fetch3D %100 ücretsizdir. Ücretli plan, abonelik veya ödeme adımı yoktur.",
  "Download Fetch3D directly via Discord and start using Sketchfab, CGTrader, and Fab pipelines right away.": "Fetch3D'yi doğrudan Discord üzerinden edinip Sketchfab, CGTrader ve Fab hatlarını hemen kullanmaya başlayabilirsin.",
  "No purchases.": "Satın alma yok.",
  "No refunds needed.": "İade gerekmiyor.",
  "Fetch3D is completely free software with no paid plans, subscriptions, or checkout.": "Fetch3D ücretli plan, abonelik veya ödeme içermeyen tamamen ücretsiz bir yazılımdır.",
  "Terms of": "Kullanım",
  "Service": "Koşulları",
  "Privacy": "Gizlilik",
  "Policy": "Politikası",
  "Clear guidelines for downloading and using the free Fetch3D desktop application.": "Ücretsiz Fetch3D masaüstü uygulamasını indirme ve kullanma koşulları.",
  "100% local execution, zero accounts, zero telemetry, and no data collection.": "%100 yerel çalışma, hesap yok, telemetri yok ve veri toplama yok.",
  "1. Free Desktop Software": "1. Ücretsiz Masaüstü Yazılım",
  "2. Third-Party Platforms": "2. Üçüncü Taraf Platformlar",
  "3. Acceptable Use & Assets": "3. Kullanım ve Varlık Hakları",
  "4. Disclaimer": "4. Sorumluluk Reddi",
  "5. Updates": "5. Güncellemeler",
  "1. No Accounts or Payments": "1. Hesap veya Ödeme Yok",
  "2. Local Storage Only": "2. Yalnızca Yerel Depolama",
  "3. Direct Third-Party Requests": "3. Doğrudan Üçüncü Taraf İstekleri",
  "4. Contact": "4. İletişim",
  "Fetch3D is provided free of charge for Windows 10 and Windows 11 (64-bit). There are no paid subscriptions, license keys, or hardware-locked activations.": "Fetch3D, Windows 10 ve Windows 11 (64-bit) için ücretsiz olarak sunulur. Ücretli abonelik, lisans anahtarı veya donanım kilidi yoktur.",
  "Fetch3D is an independent local desktop utility and is not affiliated with, endorsed by, or sponsored by Sketchfab, CGTrader, or Epic Games / Fab.": "Fetch3D bağımsız bir yerel masaüstü aracıdır; Sketchfab, CGTrader veya Epic Games / Fab ile bağlantılı değildir veya desteklenmemektedir.",
  "You are responsible for respecting the copyright, licensing terms, and terms of service of the third-party platforms and creators whose 3D assets you access.": "Eriştiğiniz 3D varlıkların telif haklarına, lisans koşullarına ve ilgili platformların kullanım şartlarına uymak sizin sorumluluğunuzdadır.",
  "The software is provided \"as is\" without warranties of any kind. You are solely responsible for how you use exported files in your projects.": "Yazılım hiçbir garanti verilmeksizin \"olduğu gibi\" sunulur. Dışa aktarılan dosyaların projelerinizde kullanımından kullanıcı sorumludur.",
  "These terms may be revised as Fetch3D evolves. New releases and announcements are shared on the official Discord server.": "Bu koşullar Fetch3D geliştikçe güncellenebilir. Yeni sürümler ve duyurular resmi Discord sunucusunda paylaşılır.",
  "Fetch3D requires no registration, email address, login, or payment method. We do not maintain customer accounts or billing databases.": "Fetch3D kayıt, e-posta, giriş veya ödeme yöntemi gerektirmez. Müşteri hesabı veya faturalama veritabanı tutulmaz.",
  "Your configuration file, cached viewer decoders, browser session cookies, and downloaded 3D models are stored exclusively on your own computer.": "Ayar dosyanız, önbellekteki çözücüler, tarayıcı çerezleri ve indirilen 3D modeller yalnızca kendi bilgisayarınızda saklanır.",
  "When you browse or fetch a model, requests go directly from your machine to the selected platform (Sketchfab, CGTrader, or Fab). Fetch3D does not proxy or log your browsing history.": "Bir modeli gezerken veya indirirken istekler doğrudan bilgisayarınızdan ilgili platforma gider. Fetch3D geçmişinizi kaydetmez veya aracılık etmez.",
  "Questions about privacy or local storage behavior can be asked anytime on the Fetch3D Discord community.": "Gizlilik veya yerel depolama hakkındaki sorularınızı dilediğiniz zaman Fetch3D Discord topluluğunda sorabilirsiniz.",
  "Fetch3D collects no analytics, no telemetry, and no personal data.": "Fetch3D hiçbir analiz, telemetri veya kişisel veri toplamaz.",
  "If you ever encounter a paid listing claiming to sell Fetch3D, it is unauthorized. Always get releases from our official Discord community.": "Fetch3D’yi ücretli sattığını iddia eden bir yer görürseniz yetkisizdir. Sürümleri her zaman resmi Discord topluluğumuzdan edinin.",
  "Free · Local · Windows x64": "Ücretsiz · Yerel · Windows x64"
};

  const walkTextNodes = (root) => {
    const out = [];
    const tw = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
      acceptNode(n) {
        const p = n.parentElement;
        if (!p) return NodeFilter.FILTER_REJECT;
        const tag = p.tagName;
        if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || p.closest('.iv-lang')) {
          return NodeFilter.FILTER_REJECT;
        }
        return n.nodeValue && n.nodeValue.trim() ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
      },
    });
    let cur;
    while ((cur = tw.nextNode())) out.push(cur);
    return out;
  };

  const translateString = (raw) => {
    const lead = raw.match(/^\s*/)[0];
    const trail = raw.match(/\s*$/)[0];
    const core = raw.trim().replace(/\s+/g, ' ');
    if (Object.prototype.hasOwnProperty.call(TR, core)) {
      return lead + TR[core] + trail;
    }
    return raw;
  };

  const commitLang = (target) => {
    try { localStorage.setItem(KEY, target); } catch {}
    document.documentElement.lang = target;

    const nodes = walkTextNodes(document.body);
    for (const n of nodes) {
      if (!origText.has(n)) origText.set(n, n.nodeValue);
      const base = origText.get(n);
      n.nodeValue = target === 'tr' ? translateString(base) : base;
    }

    // Format review timestamps according to active language
    const locale = target === 'tr' ? 'tr-TR' : 'en-GB';
    const dFmt = new Intl.DateTimeFormat(locale, { day: 'numeric', month: 'short', year: 'numeric' });
    document.querySelectorAll('time[data-ago]').forEach((t) => {
      if (t.dateTime) {
        const dt = new Date(t.dateTime + 'T12:00:00Z');
        if (!Number.isNaN(dt.getTime())) t.textContent = dFmt.format(dt).replace('Sept', 'Sep');
      }
    });

    // Localize img alt text on platform cards
    document.querySelectorAll('img[alt]').forEach((img) => {
      if (!img.dataset.origAlt) img.dataset.origAlt = img.alt;
      img.alt = target === 'tr' && Object.prototype.hasOwnProperty.call(TR, img.dataset.origAlt)
        ? TR[img.dataset.origAlt]
        : img.dataset.origAlt;
    });

    document.querySelectorAll('input[placeholder], textarea[placeholder]').forEach((el) => {
      if (!origPlaceholder.has(el)) origPlaceholder.set(el, el.placeholder);
      const base = origPlaceholder.get(el);
      el.placeholder = target === 'tr' && Object.prototype.hasOwnProperty.call(TR, base.trim())
        ? TR[base.trim()]
        : base;
    });

    if (target === 'tr') {
      document.title = origTitle
        .replace('Free 3D Model Hub for Sketchfab, CGTrader & Fab', 'Sketchfab, CGTrader ve Fab için Ücretsiz 3D Model Merkezi')
        .replace('Platforms -', 'Platformlar -')
        .replace('Reviews -', 'Yorumlar -')
        .replace('Status -', 'Durum -')
        .replace('FAQ -', 'SSS -')
        .replace('Terms of Service -', 'Kullanım Koşulları -')
        .replace('Privacy Policy -', 'Gizlilik Politikası -')
        .replace('Free App -', 'Ücretsiz Uygulama -')
        .replace('No Paid Plans -', 'Ücretli Plan Yok -')
        .replace('Sketchfab Pipeline -', 'Sketchfab Hattı -')
        .replace('CGTrader Pipeline -', 'CGTrader Hattı -')
        .replace('Fab Pipeline -', 'Fab Hattı -');
    } else {
      document.title = origTitle;
    }

    document.querySelectorAll('.iv-lang button[data-lang]').forEach((btn) => {
      const on = btn.dataset.lang === target;
      btn.classList.toggle('is-on', on);
      btn.setAttribute('aria-pressed', String(on));
    });
  };

  let busy = false;
  const applyLang = (lang, animate = false) => {
    const target = lang === 'tr' ? 'tr' : 'en';
    const current = document.documentElement.lang === 'tr' ? 'tr' : 'en';
    if (!animate || reduce.matches || target === current) {
      commitLang(target);
      return;
    }
    if (busy) return;
    busy = true;
    const els = [...new Set(walkTextNodes(document.body).map((n) => n.parentElement).filter(Boolean))];
    for (const el of els) el.classList.add('iv-txt-anim');
    requestAnimationFrame(() => {
      for (const el of els) el.classList.add('iv-txt-out');
    });
    setTimeout(() => {
      commitLang(target);
      requestAnimationFrame(() => {
        for (const el of els) el.classList.remove('iv-txt-out');
      });
    }, 150);
    setTimeout(() => {
      for (const el of els) el.classList.remove('iv-txt-anim', 'iv-txt-out');
      busy = false;
    }, 340);
  };

  const bindToggle = (wrap) => {
    if (wrap.dataset.langBound) return;
    wrap.dataset.langBound = '1';
    wrap.addEventListener('click', (e) => {
      const btn = e.target.closest('button[data-lang]');
      if (btn) applyLang(btn.dataset.lang, true);
    });
  };

  const mount = () => {
    document.querySelectorAll('.iv-lang').forEach(bindToggle);
    let saved = 'en';
    try { saved = localStorage.getItem(KEY) || 'en'; } catch {}
    if (saved === 'tr') applyLang('tr', false);
  };

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount);
  else mount();
})();

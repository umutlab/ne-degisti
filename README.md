# Ne Değişti

İki PDF arasında neyin değiştiğini gösteren Windows uygulaması.

## Kullanım
1. [Son sürümden](https://github.com/umutlab/ne-degisti/releases/latest) `NeDegisti.exe` dosyasını indirip aç (kurulum gerekmez).
2. İki PDF'i pencereye sürükle (tarihi eski olan "Eski" sayılır) ya da "Seç…" ile seç.
3. Kırmızı `−` silinen, yeşil `+` eklenen, `~` değişen satırdır; değişen kelimeler koyu boyanır.

`F3` / `Shift+F3` sonraki / önceki değişikliğe gider. Sağ tık satırı kopyalar. "Raporu kaydet…" farkları `.txt` olarak yazar.

Sınırlar: yalnızca metin karşılaştırılır. Taranmış (resim) PDF'ler, görseller ve sayfa tasarımı kapsam dışıdır. En fazla 200 MB ve 5000 sayfa.

## Derleme
```powershell
cargo build --release
```

## Güncellemeler
Uygulama her açılışta ve "Güncellemeleri denetle" düğmesiyle bu deponun son sürümünü sorar; yeniyse indirme sayfasını açmayı önerir. Kendiliğinden hiçbir şey indirmez.

Yeni sürüm çıkarmak için `Cargo.toml` içindeki `version` değerini artır, derle ve aynı numaralı etiketle (ör. `v0.2.0`) `.exe` dosyasını içeren bir Release yayınla.

## Testler
```powershell
cargo test
```
`cargo test -- --ignored` güncelleme denetimini gerçek GitHub'a karşı dener.

Tasarım notu: [docs/superpowers/specs/2026-12-16-ne-degisti-design.md](docs/superpowers/specs/2026-12-16-ne-degisti-design.md)

## Lisans
[MIT](LICENSE)

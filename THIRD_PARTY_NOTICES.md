# 第三者ソフトウェアの帰属

`src/text.rs` のgTTS互換前処理・分割規則と、`src/synthesis.rs` のRPC構成はgTTS 2.5.4を参考にしています。gTTSはMIT Licenseです。RustコードはPythonを実行時に使用しません。

上流：[pndurette/gTTS](https://github.com/pndurette/gTTS)、[ライセンス](https://github.com/pndurette/gTTS/blob/v2.5.4/LICENSE)。依存クレートやFFmpeg等にも各プロジェクトのライセンスが適用されます。配布する実バイナリ・コンテナの依存とライセンス一覧は、別環境で依存解決後に確認してください。

```text
The MIT License (MIT)

Copyright © 2014-2024 Pierre Nicolas Durette & Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

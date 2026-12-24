# 本地区域OCR端口

SCR的生产端口为`crates/capture-screen-windows/src/text_parser.rs`，只向MDL固定的本地OCR provider传PNG字节和来源/修订/epochs。实际PP-OCRv4算子复用`workers/inference/host/worker.py`及既有AppContainer启动器，不复制另一套模型加载或放宽沙箱。输入裁剪在可信SCR模块中完成，完整模型版本由MDL manifest核对。

没有已注册VLM或外部OCR回退。失败以缺口表示；保留原文、框、hash和解析版本，不能补造屏幕外全文。真实区域与数字质量证据见SCR-003。

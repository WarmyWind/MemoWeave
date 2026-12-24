# 公开真实资料

`acquire.py` 获取并锁定真实工程设计资料、截图/示意图、AMI 项目会议音频及人工标注。原始文件放在不提交的 `data/public/raw/`；锁文件与 inventory 保留作者、许可证、固定提交、URL、字节数和 SHA-256。首次获取后再次获取会核对内容，失败会显式返回非零退出码。

```powershell
.venv/Scripts/python.exe evals/fixtures/public/acquire.py
```

来源：

- [PowerToys 设计资料](https://github.com/microsoft/PowerToys/tree/main/doc/specs)，Microsoft 及贡献者，MIT。
- [Windows Terminal 设计资料](https://github.com/microsoft/terminal/tree/main/doc/specs)，Microsoft 及贡献者，MIT。
- [AMI Meeting Corpus](https://groups.inf.ed.ac.uk/ami/download/)，AMI Consortium，[CC BY 4.0](https://groups.inf.ed.ac.uk/ami/corpus/license.shtml)。这是公开会议研究语料，包含角色化项目会议；不把它描述成未经干预的用户日常工作。

截图和示意图分别人工标记后再进入 OCR 评分；下载文件不是已经标注的准确率测试集。会议标注提供说话区间/词语与参与者映射，不能把含串音的整条耳麦通道都当成某个人的干净声纹。

原资料时间、下载时间和仿真回放时间是独立字段。未知原时间保留 null，HTTP 修改日期不充当工作发生时间。后续转换、裁剪、加噪、缩放和人为对照例均记录 derived_from 与变换参数。真实资料、人工构造反例和压力负载分别评分。

# C-FND/POL/ING additive system_audio source

2026-11-14：提供方FND增加`SourceKind::SystemAudio`，POL增加独立`Channel::SystemAudio`，ING要求两者对应。既有microphone、window、imported_audio授权不包含该资源。WAC只为明确选择的进程树或完整render端点构造此来源，resource_id必须由Root发给授权资源；进程创建时间固定，不能退化为全系统或单窗口音频承诺。

原版本号保持1，既有枚举值/字段保持。扩展枚举需要消费者更新；旧客户端不得猜测未知值。手机SYN只接受microphone并继续拒绝system_audio manifest，能力协商未扩展手机音源。受影响提供方源与Schema同时更新，FND TS/Kotlin生成物重建；已运行八小时Android构建固定原APK，不受新生成物变更影响。

ING音频可用性/去重、SPC转写、IDN声学输入、UND片段/结果、TSK口述来源和RPT证据消费增加system_audio分支；不修改其他模块私有表。消费者仍通过原授权、scope、epoch和来源修订校验。WAC集成实际构造system_audio并验证ING十次重投递只有一个来源，尚未转写保持Received/Pending。全workspace检查及消费者测试需通过才纳入交付记录。

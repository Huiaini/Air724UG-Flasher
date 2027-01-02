//! 机型认证与各支持型号专属 AT 命令库。
//!
//! 命令与说明依据合宙官方《上海合宙 Cat.1 模组(展锐 8910 平台系列) AT 命令手册 V1.1.4》
//! （适用模块：Air720/Air724 系列，2025/1/17）以及各型号硬件/产品手册整理：
//! - 通用基础命令见手册第 2~4 章；网络/工程模式见第 5 章；通话/IMS 见第 6 章；
//! - GNSS 命令见第 18 章（Air820UG 为 Cat.1 + GNSS 二合一）；
//! - 2G/GSM 注册命令（AT+CREG? / AT+CGREG? / AT^SYSCONFIG）适用于 Air720UH、Air795UG 等 4G+2G 双模型号；
//! - `AT+RFTEMPERATURE?` 为 LuatOS-Air 固件扩展命令（官方 AT 手册 V1.1.4 未收录，Air724UG 实测支持）。

/// 快捷指令条目。
#[derive(Clone, Copy)]
pub struct QuickCmd {
    pub cmd: &'static str,
    /// 单元格第二行：一句话说明（含关键返回/取值）
    pub brief: &'static str,
    /// 悬停详细说明：官方功能描述
    pub detail: &'static str,
    /// 返回示例
    pub sample: &'static str,
    /// 使用提示 / 解析要点
    pub tip: &'static str,
}

/// 已支持（通过官方 8910 平台 AT 手册适配）的模组型号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelId {
    Air724UG,
    Air720UG,
    Air720UH,
    Air722UG,
    Air820UG,
    Air795UG,
}

impl ModelId {
    pub const ALL: [ModelId; 6] = [
        ModelId::Air724UG,
        ModelId::Air720UG,
        ModelId::Air720UH,
        ModelId::Air722UG,
        ModelId::Air820UG,
        ModelId::Air795UG,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ModelId::Air724UG => "Air724UG",
            ModelId::Air720UG => "Air720UG",
            ModelId::Air720UH => "Air720UH",
            ModelId::Air722UG => "Air722UG",
            ModelId::Air820UG => "Air820UG",
            ModelId::Air795UG => "Air795UG",
        }
    }

    /// 官方平台
    pub fn platform(self) -> &'static str {
        "展锐 UIS8910DM（RDA8910）"
    }

    /// 网络制式 / 定位等机型特性
    pub fn features(self) -> &'static str {
        match self {
            ModelId::Air724UG => "LTE Cat.1（4G 单模）· VoLTE",
            ModelId::Air720UG => "LTE Cat.1（4G 单模）· 经典 Cat.4 封装 · VoLTE",
            ModelId::Air720UH => "LTE Cat.1 + GSM（4G/2G 双模）· 2G 语音",
            ModelId::Air722UG => "LTE Cat.1（4G 单模）· 小尺寸 LGA",
            ModelId::Air820UG => "LTE Cat.1 + GNSS 定位二合一",
            ModelId::Air795UG => "LTE Cat.1 + GSM（4G/2G 双模）· 全球通频段",
        }
    }

    /// 是否支持 GSM / 2G（需要 2G 注册类命令）
    pub fn has_gsm(self) -> bool {
        matches!(self, ModelId::Air720UH | ModelId::Air795UG)
    }

    /// 是否带 GNSS 定位
    pub fn has_gnss(self) -> bool {
        matches!(self, ModelId::Air820UG)
    }

    /// 专属快捷命令（顺序即弹窗展示顺序）
    pub fn quick_cmds(self) -> &'static [QuickCmd] {
        match self {
            ModelId::Air724UG => &QUICK_AIR724UG,
            ModelId::Air720UG => &QUICK_AIR720UG,
            ModelId::Air720UH => &QUICK_AIR720UH,
            ModelId::Air722UG => &QUICK_AIR722UG,
            ModelId::Air820UG => &QUICK_AIR820UG,
            ModelId::Air795UG => &QUICK_AIR795UG,
        }
    }

    /// 专属命令所依据的官方文档
    pub fn doc_basis(self) -> &'static str {
        if self.has_gnss() {
            "官方《展锐 8910 平台系列 AT 命令手册 V1.1.4》第 18 章 GNSS + Air820UG 硬件手册"
        } else if self.has_gsm() {
            "官方《展锐 8910 平台系列 AT 命令手册 V1.1.4》（4G/2G 双模型号）"
        } else {
            "官方《展锐 8910 平台系列 AT 命令手册 V1.1.4》（Cat.1 型号）"
        }
    }
}

/// 从任意文本（AT+CGMM 返回、ATI/AT+CGMR 固件版本串等）识别模组型号。
pub fn detect_model_id(text: &str) -> Option<ModelId> {
    let up = text.to_uppercase();
    // 先匹配更长的型号关键字，避免 Air720UH 被 Air720U 之类误判
    if up.contains("AIR724UG") {
        Some(ModelId::Air724UG)
    } else if up.contains("AIR720UH") {
        Some(ModelId::Air720UH)
    } else if up.contains("AIR720UG") {
        Some(ModelId::Air720UG)
    } else if up.contains("AIR722UG") {
        Some(ModelId::Air722UG)
    } else if up.contains("AIR820UG") {
        Some(ModelId::Air820UG)
    } else if up.contains("AIR795UG") {
        Some(ModelId::Air795UG)
    } else {
        None
    }
}

/// 当前机型的自动轮询命令：主轮询（每 10 秒）。
/// 4G+2G 双模型号额外轮询 AT+CREG? 以覆盖 2G 驻网状态；纯 4G 型号仅查 LTE 注册 AT+CEREG?。
pub fn poll_cmds(model: Option<ModelId>) -> &'static [(&'static str, &'static str)] {
    match model {
        Some(m) if m.has_gsm() => &[
            ("AT+CPIN?", "+CPIN:"),
            ("AT+CSQ", "+CSQ:"),
            ("AT+CESQ", "+CESQ:"),
            ("AT+CEREG?", "+CEREG:"),
            ("AT+CREG?", "+CREG:"),
            ("AT+COPS?", "+COPS:"),
        ],
        _ => &[
            ("AT+CPIN?", "+CPIN:"),
            ("AT+CSQ", "+CSQ:"),
            ("AT+CESQ", "+CESQ:"),
            ("AT+CEREG?", "+CEREG:"),
            ("AT+COPS?", "+COPS:"),
        ],
    }
}

// --------------------------------------------------------------------------- //
// 通用基础命令（各型号共用，型号相关字段在专属命令里单独给出）
// --------------------------------------------------------------------------- //
const C_AT: QuickCmd = QuickCmd {
    cmd: "AT",
    brief: "通讯测试：模块在线返回 OK",
    detail: "测试串口通讯与波特率是否正常；模块在线时返回 OK，无响应请检查串口、波特率或供电。",
    sample: "AT\nOK",
    tip: "上电后先发 AT，确认模块在线再发其他指令",
};
const C_HVER: QuickCmd = QuickCmd {
    cmd: "AT^HVER",
    brief: "平台硬件版本：RDA8910",
    detail: "查询平台硬件版本（官方手册 2.9）。展锐 8910 系列返回 ^HVER: RDA8910，用于机型认证时确认平台。",
    sample: "^HVER: RDA8910\nOK",
    tip: "连接后软件会自动发送 AT+CGMM 与 AT^HVER 完成机型认证",
};
const C_CGSN: QuickCmd = QuickCmd {
    cmd: "AT+CGSN",
    brief: "设备 IMEI：15 位数字",
    detail: "查询模块 IMEI（官方手册 2.4），返回 15 位数字。",
    sample: "359759002514931\nOK",
    tip: "设备身份核对、物联网卡绑定常用",
};
const C_CCID: QuickCmd = QuickCmd {
    cmd: "AT+CCID",
    brief: "SIM 卡 ICCID：20 位卡号",
    detail: "查询 SIM 卡 ICCID（官方手册 2.5，同时支持 AT+ICCID，返回带 +ICCID: 前缀）。",
    sample: "89860117831003134201\nOK",
    tip: "ICCID 是 SIM 卡唯一编号，不是手机号；未插卡会返回 ERROR",
};
const C_CIMI: QuickCmd = QuickCmd {
    cmd: "AT+CIMI",
    brief: "用户识别码 IMSI：460 开头 15 位",
    detail: "查询 IMSI（官方手册 2.6），15 位数字，前 3 位 460 表示中国。",
    sample: "460001841426414\nOK",
    tip: "IMSI 存在 SIM 卡里，未插卡/未读卡会返回 ERROR",
};
const C_CPIN: QuickCmd = QuickCmd {
    cmd: "AT+CPIN?",
    brief: "SIM 卡状态：READY 正常 / 未插卡报错",
    detail: "查询 SIM 卡与 PIN 码状态（官方手册 4.4）：READY 卡正常；SIM PIN 需解锁；SIM REMOVED 未检测到卡；+CME ERROR: 10 表示未插卡。",
    sample: "+CPIN: READY\nOK",
    tip: "未插卡或接触不良常返回 +CME ERROR: 10",
};
const C_CSQ: QuickCmd = QuickCmd {
    cmd: "AT+CSQ",
    brief: "信号强度：0~31 有效（99 未知）",
    detail: "查询信号质量（官方手册 5.1）：+CSQ: <rssi>,<ber>；rssi 0~31 有效（31 最强，99 未知/无信号）。",
    sample: "+CSQ: 19,99\nOK",
    tip: "看 4G 具体 RSRP/RSRQ 请用 AT+CESQ",
};
const C_CESQ: QuickCmd = QuickCmd {
    cmd: "AT+CESQ",
    brief: "扩展信号：RSRQ / RSRP 等 4G 指标",
    detail: "查询扩展信号质量（官方手册 5.2）：+CESQ: <rxlev>,<ber>,<rscp>,<ecno>,<rsrq>,<rsrp>；4G 看最后两位（255 表示不可用）。",
    sample: "+CESQ: 99,99,255,255,25,52\nOK",
    tip: "rsrq 0~34、rsrp 0~97 为有效索引，数值越大信号越好",
};
const C_CEREG: QuickCmd = QuickCmd {
    cmd: "AT+CEREG?",
    brief: "LTE 注册：0,1 本地 / 0,5 漫游",
    detail: "查询 E-UTRAN(LTE) 网络注册状态（官方手册 5.5）：+CEREG: <n>,<stat>[,\"<tac>\",\"<ci>\",<AcT>]；stat 1 本地已注册、5 漫游、2 搜索中、3 被拒、0 未注册。",
    sample: "+CEREG: 2,1,\"e3d0\",\"00dc7304\",7\nOK",
    tip: "4G 驻网状态看 CEREG；4G+2G 双模在 2G 网络下再结合 AT+CREG? 判断",
};
const C_CREG: QuickCmd = QuickCmd {
    cmd: "AT+CREG?",
    brief: "2G/GSM 注册：0,1 本地已注册",
    detail: "查询 GSM/2G 网络注册状态（官方手册 5.4）：+CREG: <n>,<stat>[,\"<lac>\",\"<ci>\",<act>]；stat 1 本地已注册、5 漫游。",
    sample: "+CREG: 0,1\nOK",
    tip: "Air720UH / Air795UG 等 4G+2G 双模模组在 2G 网络下用这条判断驻网",
};
const C_CGREG: QuickCmd = QuickCmd {
    cmd: "AT+CGREG?",
    brief: "GPRS/2G 分组域注册状态",
    detail: "查询 GPRS 网络注册状态（官方手册 9.1）：+CGREG: <n>,<stat>[,\"<lac>\",\"<ci>\",<act>]。",
    sample: "+CGREG: 0,1\nOK",
    tip: "4G+2G 双模模组在 2G 网络下核对 PS 域注册",
};
const C_CGATT: QuickCmd = QuickCmd {
    cmd: "AT+CGATT?",
    brief: "PS 域附着：1 已附着 / 0 未附着",
    detail: "查询 GPRS/PS 域附着状态（官方手册 9.2）：+CGATT: 1 表示已附着数据网络，0 表示未附着。",
    sample: "+CGATT: 1\nOK",
    tip: "已注册但上不了网时，检查这里是否为 1",
};
const C_COPS: QuickCmd = QuickCmd {
    cmd: "AT+COPS?",
    brief: "当前运营商：MCC+MNC 或名称",
    detail: "查询当前注册的运营商（官方手册 5.8）：+COPS: <mode>,<format>,\"<oper>\",<AcT>；format=2 返回数字 MCC+MNC（如 46000 中国移动），AcT=7 表示 E-UTRAN(4G)、0 表示 GSM(2G)。",
    sample: "+COPS: 0,2,\"46000\",7\nOK",
    tip: "46000/46002/46004/46007/46008 移动；46001/46006/46009 联通；46003/46005/46011 电信",
};
const C_SYSINFO: QuickCmd = QuickCmd {
    cmd: "AT^SYSINFO",
    brief: "系统状态：服务/网络模式/SIM",
    detail: "查询系统信息（官方手册 5.16）：^SYSINFO: <srv_status>,<srv_domain>,<roam>,<sys_mode>,<sim_state>,<sub_mode>；sys_mode 17=LTE、3=GSM/GPRS；sim_state 1=有效、255=未插卡或 PIN 未解锁。",
    sample: "^SYSINFO: 2,3,0,17,1,7\nOK",
    tip: "一条命令快速判断是否驻网（17=LTE，3=GSM/GPRS）与 SIM 是否有效",
};
const C_CGCONTRDP: QuickCmd = QuickCmd {
    cmd: "AT+CGCONTRDP",
    brief: "当前 APN、IP 与 DNS",
    detail: "查询当前已激活承载的上下文参数（官方手册 5.7）：+CGCONTRDP: <cid>,<bearer>,\"<apn>\",\"<local IP>\",\"<subnet>\",\"<gateway>\",\"<DNS1>\",\"<DNS2>\"...",
    sample: "+CGCONTRDP: 5,7,\"CMIOT\",\"10.4.83.143.36.9.137.80...\",\"0.0.0.0...\",,\"36.158.169.100\",\"36.158.151.124\"\nOK",
    tip: "需已激活数据承载（能上网）才有内容；看实际 APN/IP 比 AT+CGDCONT? 更实用",
};
const C_CBC: QuickCmd = QuickCmd {
    cmd: "AT+CBC",
    brief: "VBAT 电压：充电状态,电量%,毫伏",
    detail: "读取 VBAT 电压（官方手册 4.25）：+CBC: <bcs>,<bcl>,<volt>；bcs 0 未充电 / 1 充电中 / 2 充电完成，bcl 电量 1~100%，volt 单位毫伏。",
    sample: "+CBC: 1,65,3871\nOK",
    tip: "概览卡「电压 · 温度」每 20 秒查询一次 AT+CBC 与 AT+RFTEMPERATURE?",
};
const C_CTEC: QuickCmd = QuickCmd {
    cmd: "AT+CTEC?",
    brief: "RAT 设置：0 自动 / 2 GSM / 4 LTE",
    detail: "设置/查询用户偏爱的无线接入方式（官方手册 5.17，仅适用 Air720U/Air724U 等 Cat.1 模组，不适用 Air720/Air720G 等 Cat.4 模组）：+CTEC: <nCurrentRat>,<nPreferRat>；0 auto、2 GSM only、4 LTE only。",
    sample: "+CTEC: 0,0\nOK",
    tip: "锁 LTE 可发 AT+CTEC=4,4；恢复自动发 AT+CTEC=0,0",
};
const C_BANDIND: QuickCmd = QuickCmd {
    cmd: "AT*BANDIND?",
    brief: "当前工作频段与接入技术",
    detail: "查询当前工作频段（官方手册 5.14）：*BANDIND: <n>[,<band>,<AcT>]；AcT 7=E-UTRAN(LTE)、0=GSM、3=GSM w/EGPRS。",
    sample: "*BANDIND: 0,1,7\nOK",
    tip: "band 取值随 AcT 不同，详见官方手册 5.14 频段对照表",
};
const C_EEMGINFO: QuickCmd = QuickCmd {
    cmd: "AT+EEMGINFO?",
    brief: "工程模式：LTE 服务小区信息",
    detail: "工程模式下查询 GSM/UMTS/LTE 网络参数（官方手册 5.25/5.26）：需先发 AT+EEMOPT=1 进入查询模式，返回 +EEMGINFO:<state>,<nw_type> 及 +EEMLTESVC 等。",
    sample: "+EEMGINFO: 3, 2\nOK",
    tip: "连接后软件已自动下发 AT+EEMOPT=1；nw_type 2=LTE、0=GSM",
};
const C_RFTEMP: QuickCmd = QuickCmd {
    cmd: "AT+RFTEMPERATURE?",
    brief: "射频温度（LuatOS-Air 扩展命令）",
    detail: "LuatOS-Air 固件扩展命令，返回射频温度（℃）；官方 AT 命令手册 V1.1.4 未收录，Air724UG 实测返回 +RFTEMPERATURE: 18.75。",
    sample: "+RFTEMPERATURE: 18.75\nOK",
    tip: "概览卡「电压 · 温度」每 20 秒查询一次",
};
const C_CNETLIGHT: QuickCmd = QuickCmd {
    cmd: "AT+CNETLIGHT",
    brief: "网络状态指示灯：=1 开 / =0 关",
    detail: "打开/关闭网络状态指示灯（官方手册 4.27，控制 NET_MODE / NET_STATUS 管脚）。",
    sample: "AT+CNETLIGHT=1\nOK",
    tip: "查询开关状态用 AT+CNETLIGHT?",
};
const C_CADC: QuickCmd = QuickCmd {
    cmd: "AT+CADC?",
    brief: "读取 ADC 电压：+CADC: id,毫伏",
    detail: "读取 ADC（官方手册 4.24）：+CADC:<adc_id>,<volt>，adc_id 0/1 两路，volt 单位毫伏。",
    sample: "+CADC: 0,1234\nOK",
    tip: "设置 ADC 模式用 AT+CADC=<adc_id>,<mode>（0 禁用 / 1 启用）",
};
const C_SIMCROSS: QuickCmd = QuickCmd {
    cmd: "AT+SIMCROSS?",
    brief: "SIM 卡槽切换：0 SIM0 / 1 SIM1",
    detail: "SIM 卡切换（官方手册 4.28）：AT+SIMCROSS=1 切换成内置贴片卡或 SIM1；查询返回 +SIMCROSS:<0/1>。",
    sample: "+SIMCROSS: 0\nOK",
    tip: "关机保存、需重启生效；Air720UG 双卡单待时使用",
};
const C_SECUREBOOT: QuickCmd = QuickCmd {
    cmd: "AT*SECUREBOOT?",
    brief: "安全启动开关（Air720U/Air724U）",
    detail: "SECURE BOOT 使能开关（官方手册 4.31，仅适用于合宙 4G CAT1 模块 Air720U/Air724U 系列）：执行 AT*SECUREBOOT 或读取 AT*SECUREBOOT?。",
    sample: "*SECUREBOOT: 0\nOK",
    tip: "操作安全启动前请确认固件已签名，避免模组无法启动",
};
const C_SYSCONFIG: QuickCmd = QuickCmd {
    cmd: "AT^SYSCONFIG?",
    brief: "网络模式：2 自动 / 13 GSM / 16 LTE+GSM",
    detail: "设置/查询系统模式（官方手册 5.6）：^SYSCONFIG:<mode>,<acqorder>,<roam>,<srvdomain>；mode 2 自动、13 GSM ONLY、16 LTE+UTRAN+GSM。",
    sample: "^SYSCONFIG: 2,0,1,3\nOK",
    tip: "4G+2G 双模模组可发 AT^SYSCONFIG=2,0,1,3 恢复自动选网",
};
const C_CGNSPWR: QuickCmd = QuickCmd {
    cmd: "AT+CGNSPWR=1",
    brief: "打开 GNSS 定位电源（Air820UG）",
    detail: "GNSS 电源开关（官方手册 18.1）：AT+CGNSPWR=1 打开、=0 关闭；Air820UG 支持 AT+CGNSPWR=2 自适应打开 GPS 芯片。",
    sample: "AT+CGNSPWR=1\nOK",
    tip: "查询开关状态用 AT+CGNSPWR?；首次定位请在室外开阔环境",
};
const C_CGNSINF: QuickCmd = QuickCmd {
    cmd: "AT+CGNSINF",
    brief: "读取 GNSS 定位：经纬度 / 时间 / 卫星数",
    detail: "读取 GNSS 信息（官方手册 18.2）：+CGNSINF: <GNSS run status>,<Fix status>,<UTC date & Time>,<Latitude>,<Longitude>,<MSL Altitude>,<Speed>,<Course>,<Fix Mode>,...；第 1 字段 1=GNSS ON，第 2 字段 1=已定位。",
    sample: "+CGNSINF: 1,1,20270102103000.000,31.230416,121.473701,12.3,0.0,0.0,1,,,,,,,12,8,0,,38,,,\nOK",
    tip: "返回 1,0,... 表示 GNSS 已开但未定位：检查有源天线、室外环境与 AT+CGNSPWR=1",
};
const C_CGNSTST: QuickCmd = QuickCmd {
    cmd: "AT+CGNSTST=1",
    brief: "GNSS NMEA 原始数据透传到 AT 口",
    detail: "将读取到的 GNSS 数据发送到 AT 口（官方手册 18.4）：AT+CGNSTST=1 打开 NMEA 原始流（$GNGGA/$GNRMC 等），=0 关闭。",
    sample: "AT+CGNSTST=1\nOK",
    tip: "排查不定位时看有无 $GNGGA/$GNRMC 输出；用完记得 AT+CGNSTST=0",
};
const C_CGNSVER: QuickCmd = QuickCmd {
    cmd: "AT+CGNSVER",
    brief: "读取 GNSS 芯片版本",
    detail: "读取 GNSS 版本（官方手册 18.6）：返回 GNSS 芯片/固件版本字符串与 OK。",
    sample: "AT6558...\nOK",
    tip: "核对 GNSS 芯片型号与固件版本",
};
const C_RESET: QuickCmd = QuickCmd {
    cmd: "AT+RESET",
    brief: "重启模块：返回 OK 后重新开机",
    detail: "重启模块（官方手册 2.13）；返回 OK 后模块重新启动，会短暂掉线并自动重连，重启后等待 2~5 秒再发 AT。",
    sample: "AT+RESET\nOK",
    tip: "重启期间串口可能短暂断开，等待自动重连即可",
};

// --------------------------------------------------------------------------- //
// 型号相关的基础命令（ATI / AT+CGMM / AT+CGMR 的示例与说明按型号区分）
// --------------------------------------------------------------------------- //
macro_rules! model_ident_cmds {
    ($ati:ident, $cgmm:ident, $cgmr:ident, $model:literal, $ati_sample:literal) => {
        const $ati: QuickCmd = QuickCmd {
            cmd: "ATI",
            brief: concat!("产品信息：", $model, " 固件版本"),
            detail: concat!(
                "查询产品信息（官方手册 2.7），返回厂商与固件版本字符串，用于确认 ",
                $model,
                " 的 AT 固件版本。"
            ),
            sample: $ati_sample,
            tip: concat!("确认 ", $model, " 的固件版本与 AT 固件是否匹配"),
        };
        const $cgmm: QuickCmd = QuickCmd {
            cmd: "AT+CGMM",
            brief: concat!("机型认证：查询模块型号（", $model, "）"),
            detail: concat!(
                "查询模块型号（官方手册 2.2）：返回 +CGMM: \"",
                $model,
                "\"。软件连接后自动发送本命令完成机型认证，并自动切换 ",
                $model,
                " 专属 AT 命令。"
            ),
            sample: concat!("+CGMM: \"", $model, "\"\nOK"),
            tip: "机型认证主命令：连接后自动查询并识别型号",
        };
        const $cgmr: QuickCmd = QuickCmd {
            cmd: "AT+CGMR",
            brief: concat!("软件版本标识（", $model, "）"),
            detail: concat!(
                "查询模块软件版本标识（官方手册 2.3），返回带 +CGMR: 前缀的版本字符串，内容与 ATI 一致。"
            ),
            sample: $ati_sample,
            tip: "排查/核对固件版本时使用",
        };
    };
}

model_ident_cmds!(
    C_ATI_724,
    C_CGMM_724,
    C_CGMR_724,
    "Air724UG",
    "AirM2M_Air724UG_V401874_LTE_AT\nOK"
);
model_ident_cmds!(
    C_ATI_720UG,
    C_CGMM_720UG,
    C_CGMR_720UG,
    "Air720UG",
    "AirM2M_Air720UG_V401874_LTE_AT\nOK"
);
model_ident_cmds!(
    C_ATI_720UH,
    C_CGMM_720UH,
    C_CGMR_720UH,
    "Air720UH",
    "AirM2M_Air720UH_V401874_LTE_AT\nOK"
);
model_ident_cmds!(
    C_ATI_722,
    C_CGMM_722,
    C_CGMR_722,
    "Air722UG",
    "AirM2M_Air722UG_V401874_LTE_AT\nOK"
);
model_ident_cmds!(
    C_ATI_820,
    C_CGMM_820,
    C_CGMR_820,
    "Air820UG",
    "AirM2M_Air820UG_V401874_LTE_AT\nOK"
);
model_ident_cmds!(
    C_ATI_795,
    C_CGMM_795,
    C_CGMR_795,
    "Air795UG",
    "AirM2M_Air795UG_V401874_LTE_AT\nOK"
);

// VoLTE 命令按型号区分：纯 4G Cat.1 需开启，4G+2G 双模 2G 可直接语音
const C_SETVOLTE_724: QuickCmd = QuickCmd {
    cmd: "AT+SETVOLTE",
    brief: "VoLTE 开关：Air724UG 通话需 =1 开启",
    detail: "打开/查询 VoLTE 功能（官方手册 6.1）：对于只支持 4G 的 Cat.1 模组（Air724UG、Air720UG），需 AT+SETVOLTE=1 才能进行语音通话；查询返回 +SETVOLTE: <0/1>。",
    sample: "AT+SETVOLTE=1\nOK",
    tip: "查询用 AT+SETVOLTE?；VoLTE 注册状态看 AT+CIREG?",
};
const C_SETVOLTE_720UG: QuickCmd = QuickCmd {
    cmd: "AT+SETVOLTE",
    brief: "VoLTE 开关：Air720UG 通话需 =1 开启",
    detail: "打开/查询 VoLTE 功能（官方手册 6.1）：Air720UG 仅支持 4G，需 AT+SETVOLTE=1 打开 VoLTE 才能进行语音通话；查询返回 +SETVOLTE: <0/1>。",
    sample: "AT+SETVOLTE=1\nOK",
    tip: "查询用 AT+SETVOLTE?；VoLTE 注册状态看 AT+CIREG?",
};
const C_SETVOLTE_722: QuickCmd = QuickCmd {
    cmd: "AT+SETVOLTE",
    brief: "VoLTE 开关：Air722UG 通话需 =1 开启",
    detail: "打开/查询 VoLTE 功能（官方手册 6.1，适用 Air720U/Air724U 等 Cat.1 模组）：AT+SETVOLTE=1 开启 VoLTE，查询返回 +SETVOLTE: <0/1>。",
    sample: "AT+SETVOLTE=1\nOK",
    tip: "查询用 AT+SETVOLTE?；VoLTE 注册状态看 AT+CIREG?",
};
const C_SETVOLTE_820: QuickCmd = QuickCmd {
    cmd: "AT+SETVOLTE",
    brief: "VoLTE 开关：Air820UG 通话需 =1 开启",
    detail: "打开/查询 VoLTE 功能（官方手册 6.1，适用 Air720U/Air724U 等 Cat.1 模组）：Air820UG 支持 VoLTE 语音，AT+SETVOLTE=1 开启。",
    sample: "AT+SETVOLTE=1\nOK",
    tip: "查询用 AT+SETVOLTE?；VoLTE 注册状态看 AT+CIREG?",
};
const C_SETVOLTE_UH: QuickCmd = QuickCmd {
    cmd: "AT+SETVOLTE",
    brief: "VoLTE 开关：Air720UH 2G 可直接语音",
    detail: "打开/查询 VoLTE 功能（官方手册 6.1）：Air720UH 支持 4G+2G，2G 本身支持语音通话，不需要打开 VoLTE 也能通话；需要 VoLTE 时仍可用 AT+SETVOLTE=1 开启。",
    sample: "AT+SETVOLTE=1\nOK",
    tip: "2G 语音无需开启；查询用 AT+SETVOLTE?",
};
const C_SETVOLTE_795: QuickCmd = QuickCmd {
    cmd: "AT+SETVOLTE",
    brief: "VoLTE 开关：Air795UG 支持 4G/2G 语音",
    detail: "打开/查询 VoLTE 功能（官方手册 6.1）：Air795UG 支持 4G/2G 双模，2G 可直接语音通话；使用 4G VoLTE 时可用 AT+SETVOLTE=1 开启。",
    sample: "AT+SETVOLTE=1\nOK",
    tip: "2G 语音无需开启；查询用 AT+SETVOLTE?",
};
const C_CIREG: QuickCmd = QuickCmd {
    cmd: "AT+CIREG?",
    brief: "IMS 注册状态：0 未注册 / 1 已注册",
    detail: "IMS 注册状态指令（官方手册 6.20，仅适用 Air720U/Air724U 等 Cat.1 模组）：+CIREG: <type>,<reg_info>[,<ext_info>]；reg_info 0 未注册、1 已注册。",
    sample: "+CIREG: 1,1\nOK",
    tip: "配合 AT+SETVOLTE=1 检查 VoLTE 是否注册成功",
};

// --------------------------------------------------------------------------- //
// 各型号专属命令列表（24 条/型号）
// --------------------------------------------------------------------------- //
pub const QUICK_AIR724UG: [QuickCmd; 24] = [
    C_AT, C_ATI_724, C_CGMM_724, C_HVER, C_CGMR_724, C_CGSN, C_CCID, C_CPIN, C_CSQ, C_CESQ,
    C_CEREG, C_CGATT, C_COPS, C_SYSINFO, C_CGCONTRDP, C_CBC, C_SETVOLTE_724, C_CIREG, C_CTEC,
    C_BANDIND, C_EEMGINFO, C_RFTEMP, C_CNETLIGHT, C_RESET,
];

pub const QUICK_AIR720UG: [QuickCmd; 24] = [
    C_AT, C_ATI_720UG, C_CGMM_720UG, C_HVER, C_CGMR_720UG, C_CGSN, C_CCID, C_CPIN, C_CSQ, C_CESQ,
    C_CEREG, C_CGATT, C_COPS, C_SYSINFO, C_CGCONTRDP, C_CBC, C_SETVOLTE_720UG, C_CIREG, C_CTEC,
    C_BANDIND, C_SIMCROSS, C_SECUREBOOT, C_EEMGINFO, C_RESET,
];

pub const QUICK_AIR720UH: [QuickCmd; 24] = [
    C_AT, C_ATI_720UH, C_CGMM_720UH, C_HVER, C_CGMR_720UH, C_CGSN, C_CCID, C_CPIN, C_CSQ, C_CESQ,
    C_CEREG, C_CREG, C_CGREG, C_CGATT, C_COPS, C_SYSINFO, C_CGCONTRDP, C_CBC, C_CTEC, C_SYSCONFIG,
    C_BANDIND, C_SETVOLTE_UH, C_EEMGINFO, C_RESET,
];

pub const QUICK_AIR722UG: [QuickCmd; 24] = [
    C_AT, C_ATI_722, C_CGMM_722, C_HVER, C_CGMR_722, C_CGSN, C_CCID, C_CPIN, C_CSQ, C_CESQ,
    C_CEREG, C_CGATT, C_COPS, C_SYSINFO, C_CGCONTRDP, C_CBC, C_SETVOLTE_722, C_CIREG, C_CTEC,
    C_BANDIND, C_CADC, C_CNETLIGHT, C_EEMGINFO, C_RESET,
];

pub const QUICK_AIR820UG: [QuickCmd; 24] = [
    C_AT, C_ATI_820, C_CGMM_820, C_HVER, C_CGMR_820, C_CGSN, C_CCID, C_CPIN, C_CSQ, C_CESQ,
    C_CEREG, C_CGATT, C_COPS, C_SYSINFO, C_CGCONTRDP, C_CBC, C_SETVOLTE_820, C_CTEC, C_BANDIND,
    C_CGNSPWR, C_CGNSINF, C_CGNSTST, C_CGNSVER, C_RESET,
];

pub const QUICK_AIR795UG: [QuickCmd; 24] = [
    C_AT, C_ATI_795, C_CGMM_795, C_HVER, C_CGMR_795, C_CGSN, C_CCID, C_CPIN, C_CSQ, C_CESQ,
    C_CEREG, C_CREG, C_CGREG, C_CGATT, C_COPS, C_SYSINFO, C_CGCONTRDP, C_CBC, C_CTEC, C_SYSCONFIG,
    C_BANDIND, C_SETVOLTE_795, C_EEMGINFO, C_RESET,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_all_models() {
        assert_eq!(detect_model_id("+CGMM: \"Air724UG\""), Some(ModelId::Air724UG));
        assert_eq!(detect_model_id("+CGMM: \"Air720UG\""), Some(ModelId::Air720UG));
        assert_eq!(detect_model_id("+CGMM: \"Air720UH\""), Some(ModelId::Air720UH));
        assert_eq!(detect_model_id("+CGMM: \"Air722UG\""), Some(ModelId::Air722UG));
        assert_eq!(detect_model_id("+CGMM: \"Air820UG\""), Some(ModelId::Air820UG));
        assert_eq!(detect_model_id("+CGMM: \"Air795UG\""), Some(ModelId::Air795UG));
        assert_eq!(detect_model_id("LuatOS-Air_V4029_RDA8910"), None);
    }

    #[test]
    fn each_model_has_own_cmds() {
        for m in ModelId::ALL {
            let cmds = m.quick_cmds();
            assert_eq!(cmds.len(), 24, "{}", m.name());
            assert!(cmds.iter().any(|c| c.cmd == "AT+CGMM"));
            // 每个型号的 AT+CGMM 返回示例必须包含自己的型号名
            let cgmm = cmds.iter().find(|c| c.cmd == "AT+CGMM").unwrap();
            assert!(cgmm.sample.contains(m.name()), "{}", m.name());
        }
        // 2G 双模型号包含 AT+CREG?，纯 4G 型号不包含
        assert!(ModelId::Air720UH.quick_cmds().iter().any(|c| c.cmd == "AT+CREG?"));
        assert!(ModelId::Air795UG.quick_cmds().iter().any(|c| c.cmd == "AT+CREG?"));
        assert!(!ModelId::Air724UG.quick_cmds().iter().any(|c| c.cmd == "AT+CREG?"));
        // GNSS 型号包含 AT+CGNSINF
        assert!(ModelId::Air820UG.quick_cmds().iter().any(|c| c.cmd == "AT+CGNSINF"));
        assert!(!ModelId::Air724UG.quick_cmds().iter().any(|c| c.cmd == "AT+CGNSINF"));
        // 4G+2G 型号主轮询多一条 AT+CREG?
        assert_eq!(poll_cmds(Some(ModelId::Air720UH)).len(), 6);
        assert_eq!(poll_cmds(Some(ModelId::Air724UG)).len(), 5);
    }
}

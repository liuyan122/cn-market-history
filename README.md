# cn-market-history

A股与期货历史行情数据仓库，每日收盘后自动增量更新。

## 数据范围
- stock/：沪深全市场 A 股日线（5227 只，近六年，来源：通达信扩展行情，未复权）
- futures/：期货主连多周期 K 线（410 个文件：82 品种 x 5/15/30/60/1800 秒周期，来源：天勤 TqSdk）

## 使用
    git clone --depth 1 https://github.com/liuyan122/cn-market-history.git

## 更新时间
每个交易日 16:30 收盘数据更新完成后约 10 分钟内推送。

#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""全市场选股模型 第1-2天补跑（2026-12-24）
第1天: 数据管线+特征工程（全市场量价因子, 标签=次日买持20日卖方向, 按日期切分防泄漏）
第2天: 轻量基线（逻辑回归 + LightGBM）
产出: /content/colab_out/ 下样本 parquet + result.json
"""
import os, json, glob, time
import numpy as np
import pandas as pd

T0 = time.time()
STOCK_DIR = '/content/cn-market-history/stock'
OUT = '/content/colab_out'
os.makedirs(OUT, exist_ok=True)
LOOKBACK_DAYS = 6          # 近6年
LABEL_H = 20               # 持有20个交易日
REPORT = {}

def log(*a):
    print(f'[{round(time.time()-T0,1)}s]', *a, flush=True)

# ---------- 1. 加载全市场日线 ----------
files = sorted(glob.glob(os.path.join(STOCK_DIR, '*.csv')))
files = [f for f in files if os.path.basename(f)[0] in 'shb']
log('stock files:', len(files))

frames = []
for i, f in enumerate(files):
    code = os.path.basename(f)[:-4]
    try:
        df = pd.read_csv(f, parse_dates=['time'])
    except Exception:
        continue
    if len(df) < 260:
        continue
    df = df.tail(int(LOOKBACK_DAYS*250)+LABEL_H+60)
    df['code'] = code
    frames.append(df[['time','code','open','high','low','close','volume','amount']])
    if (i+1) % 1000 == 0:
        log(f'loaded {i+1}/{len(files)}')
data = pd.concat(frames, ignore_index=True)
data['date'] = data['time'].dt.date
log('rows:', len(data), 'stocks:', data['code'].nunique(),
    'date range:', data['date'].min(), '~', data['date'].max())

# ---------- 2. 特征工程（量价因子） ----------
data = data.sort_values(['code','date']).reset_index(drop=True)
g = data.groupby('code')
c = data['close']; v = data['volume']
data['ret5']  = c.groupby(data['code']).pct_change(5)
data['ret10'] = c.groupby(data['code']).pct_change(10)
data['ret20'] = c.groupby(data['code']).pct_change(20)
ma20 = c.groupby(data['code']).rolling(20).mean().reset_index(0, drop=True)
sd20 = c.groupby(data['code']).rolling(20).std().reset_index(0, drop=True)
data['vol20'] = (sd20 / ma20).astype('float32')
data['vratio'] = (v / v.groupby(data['code']).rolling(20).mean().reset_index(0, drop=True)).astype('float32')
data['bias20'] = ((c - ma20) / ma20).astype('float32')
vwap20 = data['amount'].groupby(data['code']).rolling(20).mean().reset_index(0, drop=True)
data['pma20'] = (ma20 / ma20.groupby(data['code']).shift(20) - 1).astype('float32')  # 20日均线趋势
hi20 = data['high'].groupby(data['code']).rolling(20).max().reset_index(0, drop=True)
lo20 = data['low'].groupby(data['code']).rolling(20).min().reset_index(0, drop=True)
data['pos20'] = ((c - lo20) / (hi20 - lo20 + 1e-9)).astype('float32')  # 20日价格位置
data['gap'] = ((data['open'] / c.groupby(data['code']).shift(1)) - 1).astype('float32')
FEATS = ['ret5','ret10','ret20','vol20','vratio','bias20','pma20','pos20','gap']
log('features built:', FEATS)

# ---------- 3. 标签: 次日开盘买, 持有20日收盘卖 ----------
op_next = data.groupby('code')['open'].shift(-1)
cl_fut = data.groupby('code')['close'].shift(-1-LABEL_H)
data['fwd_ret'] = (cl_fut - op_next) / op_next
data['label'] = (data['fwd_ret'] > 0).astype('int8')
data['split_date'] = data['date']

df = data.dropna(subset=FEATS + ['fwd_ret']).copy()
log('usable rows:', len(df), 'label pos rate:', round(df['label'].mean(), 4))

# ---------- 4. 按全局日期 80% 分位切分 ----------
cutoff = df['date'].quantile(0.8)
tr = df[df['date'] <= cutoff]
va = df[df['date'] > cutoff]
log(f'cutoff={cutoff} train={len(tr)} val={len(va)}')

# 标准化仅用训练集统计
mu, sd = tr[FEATS].mean(), tr[FEATS].std()
trX = ((tr[FEATS] - mu) / sd).clip(-5, 5).astype('float32')
vaX = ((va[FEATS] - mu) / sd).clip(-5, 5).astype('float32')
trY, vaY = tr['label'].values, va['label'].values

# 样本落盘（parquet, 压缩）
tr.to_parquet(f'{OUT}/samples_train.parquet', compression='snappy')
va.to_parquet(f'{OUT}/samples_val.parquet', compression='snappy')
log('samples saved')

# ---------- 5. 基线模型 ----------
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import accuracy_score, roc_auc_score
res_models = {}
t1 = time.time()
lr = LogisticRegression(max_iter=500, C=0.5, n_jobs=2)
lr.fit(trX, trY)
p_lr = lr.predict_proba(vaX)[:, 1]
res_models['logreg'] = {'acc': round(accuracy_score(vaY, p_lr > 0.5), 4),
                        'auc': round(roc_auc_score(vaY, p_lr), 4)}
log('logreg done', res_models['logreg'], f'{round(time.time()-t1,1)}s')

t2 = time.time()
import lightgbm as lgb
lgbm = lgb.LGBMClassifier(n_estimators=300, num_leaves=63, learning_rate=0.05,
                          subsample=0.8, colsample_bytree=0.8,
                          random_state=42, n_jobs=2, verbose=-1)
lgbm.fit(trX, trY)
p_gb = lgbm.predict_proba(vaX)[:, 1]
res_models['lightgbm'] = {'acc': round(accuracy_score(vaY, p_gb > 0.5), 4),
                          'auc': round(roc_auc_score(vaY, p_gb), 4)}
log('lightgbm done', res_models['lightgbm'], f'{round(time.time()-t2,1)}s')

# 特征重要性
imp = dict(sorted(zip(FEATS, lgbm.feature_importances_.tolist()), key=lambda x: -x[1]))
baseline_acc = max(vaY.mean(), 1 - vaY.mean())

REPORT = {
    'task': '第1-2天补跑: 数据管线+特征工程+轻量基线',
    'run_date': '2026-12-24',
    'stocks': int(data['code'].nunique()),
    'rows_total': int(len(df)), 'train_rows': int(len(tr)), 'val_rows': int(len(va)),
    'cutoff_date': str(cutoff),
    'features': FEATS, 'label': f'次日开盘买持{LABEL_H}日收盘卖方向',
    'train_pos_rate': round(float(trY.mean()), 4), 'val_pos_rate': round(float(vaY.mean()), 4),
    'all_up_baseline_acc': round(float(baseline_acc), 4),
    'models': res_models, 'lgbm_importance': imp,
    'device': 'cpu (sklearn/lightgbm)',
    'notes': '11打法信号矩阵由老黄牛并行计算中, 下一轮并入重训',
}
json.dump(REPORT, open(f'{OUT}/result.json', 'w'), ensure_ascii=False, indent=1)
log('REPORT:', json.dumps(REPORT, ensure_ascii=False)[:600])
print('ALL_DONE', flush=True)

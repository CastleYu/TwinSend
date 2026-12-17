package io.github.castleyu.twinsend;

import android.app.*;
import android.content.*;
import android.database.Cursor;
import android.graphics.*;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.*;
import android.provider.OpenableColumns;
import android.text.InputType;
import android.view.*;
import android.widget.*;
import org.json.*;
import java.io.*;
import java.util.*;
import static java.nio.charset.StandardCharsets.UTF_8;

public final class MainActivity extends Activity {
    static { System.loadLibrary("twinsend"); System.loadLibrary("bridge"); }
    static native byte[] invoke(byte[] data);
    static final int DARK=0xff202242, SUB=0xff606482, PURPLE=0xff5e51d7, PALE=0xffeeecff, BG=0xfff5f5fc;
    final Handler handler=new Handler(Looper.getMainLooper());
    LinearLayout root, devices, queue;
    TextView header, note, status, total;
    EditText addr;
    Button bi, ls, pick;
    WifiManager.MulticastLock lock;
    String mode="bi", lastDevices="", lastQueue="", exportPath, target="", route="";

    final Runnable poll=new Runnable(){public void run(){
        try{ refresh(); }catch(Exception e){status.setText(e.getMessage());}
        handler.postDelayed(this,550);
    }};
    JSONObject call(String op, Object... args) throws Exception {
        JSONObject q=new JSONObject().put("op",op);
        for(int i=0;i<args.length;i+=2) q.put((String)args[i],args[i+1]);
        JSONObject response=new JSONObject(new String(invoke(q.toString().getBytes(UTF_8)),UTF_8));
        if(response.has("error"))throw new IOException(response.getString("error"));
        return response;
    }
    int dp(int x){return Math.round(x*getResources().getDisplayMetrics().density);}
    GradientDrawable bg(int color,int radius){
        GradientDrawable d=new GradientDrawable();d.setColor(color);d.setCornerRadius(dp(radius));return d;
    }
    LinearLayout row(boolean vertical){
        LinearLayout v=new LinearLayout(this);v.setOrientation(vertical?LinearLayout.VERTICAL:LinearLayout.HORIZONTAL);
        v.setGravity(Gravity.CENTER_VERTICAL);return v;
    }
    void put(LinearLayout parent,View v,int margin,boolean expand){
        boolean horizontal=parent.getOrientation()==LinearLayout.HORIZONTAL;
        LinearLayout.LayoutParams p=new LinearLayout.LayoutParams(horizontal?(expand?0:-2):-1,-2,expand&&horizontal?1:0);
        if(horizontal)p.setMarginStart(dp(margin));else p.topMargin=dp(margin);
        parent.addView(v,p);
    }
    TextView text(String s,int size,int color,boolean bold){
        TextView t=new TextView(this);t.setText(s);t.setTextSize(size);t.setTextColor(color);t.setLineSpacing(dp(2),1);
        if(bold)t.setTypeface(Typeface.DEFAULT_BOLD);return t;
    }
    interface Task{void run() throws Exception;}
    void toast(String s){Toast.makeText(this,s,Toast.LENGTH_LONG).show();}
    void show(Exception e){toast(e.getMessage()==null?e.toString():e.getMessage());}
    void paint(Button b,boolean primary){
        b.setBackground(bg(primary?PURPLE:PALE,12));b.setTextColor(primary?Color.WHITE:0xff493bb4);
    }
    Button button(String s,boolean primary,Task action){
        Button b=new Button(this);b.setAllCaps(false);b.setText(s);b.setTextSize(14);b.setTypeface(Typeface.DEFAULT_BOLD);
        b.setPadding(dp(12),dp(8),dp(12),dp(8));b.setMinHeight(dp(44));b.setMinimumHeight(dp(44));b.setMinWidth(0);b.setMinimumWidth(0);
        paint(b,primary);b.setOnClickListener(v->{try{action.run();}catch(Exception e){show(e);}});
        return b;
    }
    LinearLayout card(LinearLayout parent){
        LinearLayout v=row(true);v.setBackground(bg(Color.WHITE,20));v.setPadding(dp(18),dp(16),dp(18),dp(17));put(parent,v,12,false);return v;
    }
    void select(String protocol){
        mode=protocol;boolean twin=protocol.equals("bi");paint(bi,twin);paint(ls,!twin);
        addr.setHint(twin?"对方 IP 或 IP:58317":"对方 IP 或 IP:53317");
        note.setText(twin?"两端使用 TwinSend 时可跨重启续传。发送会暂存一份文件，完成后释放。":"使用 HTTPS。发送到另一台 TwinSend 请填端口 53318。中断后从头重发。");
    }
    @Override public void onCreate(Bundle saved){
        super.onCreate(saved);
        if(saved!=null){target=saved.getString("target","");route=saved.getString("route","");exportPath=saved.getString("export");}
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR|View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR);
        getWindow().setStatusBarColor(BG);getWindow().setNavigationBarColor(BG);
        ScrollView scroll=new ScrollView(this);scroll.setBackgroundColor(BG);scroll.setFillViewport(true);
        root=row(true);root.setGravity(Gravity.TOP);root.setPadding(dp(17),dp(16),dp(17),dp(30));
        scroll.setOnApplyWindowInsetsListener((v,insets)->{v.setPadding(0,insets.getSystemWindowInsetTop(),0,insets.getSystemWindowInsetBottom());return insets;});
        root.setFocusableInTouchMode(true);scroll.addView(root);setContentView(scroll);
        LinearLayout bar=row(false);
        TextView logo=text("⇄",29,Color.WHITE,true);logo.setGravity(Gravity.CENTER);logo.setBackground(bg(PURPLE,14));
        bar.addView(logo,new LinearLayout.LayoutParams(dp(48),dp(48)));LinearLayout title=row(true);
        put(title,text("TwinSend",25,DARK,true),0,false);header=text("正在启动…",12,SUB,false);put(title,header,2,false);
        put(bar,title,12,true);put(root,bar,4,false);
        LinearLayout panel=card(root);put(panel,text("发送文件",19,DARK,true),0,false);
        HorizontalScrollView nearby=new HorizontalScrollView(this);nearby.setHorizontalScrollBarEnabled(false);
        devices=row(false);nearby.addView(devices);put(panel,nearby,10,false);
        LinearLayout options=row(false);
        bi=button("TwinSend / BIShare",true,()->select("bi"));ls=button("LocalSend",false,()->select("ls"));
        put(options,bi,0,true);put(options,ls,7,false);put(panel,options,13,false);
        addr=new EditText(this);addr.setSingleLine(true);addr.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_URI);
        addr.setBackground(bg(BG,11));addr.setTextSize(16);addr.setTextColor(DARK);addr.setHintTextColor(SUB);addr.setPadding(dp(12),dp(12),dp(12),dp(12));
        put(panel,addr,10,false);
        pick=button("选择文件并发送   →",true,()->{
            target=addr.getText().toString().trim();route=mode;
            if(target.isEmpty()){addr.requestFocus();throw new IOException("先选择设备或输入对方地址");}
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"),1);
        });put(panel,pick,11,false);note=text("",12,SUB,false);put(panel,note,10,false);
        select(saved==null?"bi":saved.getString("mode","bi"));if(saved!=null)addr.setText(saved.getString("address",""));
        status=text("",13,0xffad3337,false);put(root,status,6,false);
        LinearLayout line=row(false);put(line,text("传输记录",19,DARK,true),0,true);total=text("",13,SUB,false);put(line,total,6,false);put(root,line,10,false);
        queue=row(true);put(root,queue,0,false);
        try{
            WifiManager wm=(WifiManager)getApplicationContext().getSystemService(Context.WIFI_SERVICE);
            if(wm!=null)lock=wm.createMulticastLock("TwinSend discovery");
            JSONObject init=call("init","data",getFilesDir().getAbsolutePath(),"inbox",new File(getFilesDir(),"inbox").getAbsolutePath(),"alias","Android · "+Build.MODEL);
            JSONArray ips=init.getJSONArray("ips");
            header.setText((ips.length()>0?ips.join(" / ").replace("\"",""):"Android")+"   ·   58317 / 53318");
        }catch(Exception e){status.setText(e.toString());}
    }
    @Override protected void onSaveInstanceState(Bundle b){
        b.putString("address",addr.getText().toString());b.putString("mode",mode);b.putString("target",target);b.putString("route",route);b.putString("export",exportPath);super.onSaveInstanceState(b);
    }
    @Override protected void onStart(){super.onStart();if(lock!=null&&!lock.isHeld())lock.acquire();handler.post(poll);}
    @Override protected void onStop(){handler.removeCallbacks(poll);if(lock!=null&&lock.isHeld())lock.release();super.onStop();}
    static String size(long n){
        String[] units={"B","KiB","MiB","GiB","TiB"};int i=0;double val=n;
        while(val>=1024&&i<4){val/=1024;i++;}
        return String.format(Locale.ROOT,val==Math.rint(val)?"%.0f %s":"%.1f %s",val,units[i]);
    }
    void action(String op,String id)throws Exception{call(op,"id",id);refresh();}
    void cleanup(File f){
        File p=f.getParentFile();
        if(p!=null&&new File(getFilesDir(),"send").equals(p.getParentFile())){if(f.exists()&&!f.delete())toast("无法清理发送副本");p.delete();}
    }
    void job(JSONObject j)throws Exception{
        String id=j.getString("id"),state=j.getString("state"),name=j.getString("name"),path=j.getString("path");
        long done=j.getLong("done"),length=j.getLong("size"),resumed=j.getLong("resumed");
        boolean send=j.getBoolean("send"),twin=j.getString("protocol").equals("bi");
        LinearLayout panel=card(queue);put(panel,text((send?"↑  ":"↓  ")+name,16,DARK,true),0,false);
        String label=state.equals("pending")?"等待确认":state.equals("done")?"已完成":state.equals("paused")?(send?"已暂停":"等待对方重新发送"):state.equals("hashing")?"计算校验值":state.equals("verifying")?"校验中":send?"发送中":"接收中";
        put(panel,text(j.getString("peer")+"  ·  "+(twin?"BIShare":"LocalSend"),13,SUB,false),4,false);
        put(panel,text(label+"   "+size(done)+" / "+size(length)+(resumed>0?"   ·   从 "+size(resumed)+" 续传":""),13,state.equals("done")?0xff176b53:PURPLE,true),5,false);
        if(!state.equals("done")&&!state.equals("pending")){
            ProgressBar progress=new ProgressBar(this,null,android.R.attr.progressBarStyleHorizontal);
            progress.setProgress((int)(100.0*done/Math.max(1,length)));progress.setProgressTintList(android.content.res.ColorStateList.valueOf(PURPLE));put(panel,progress,6,false);
        }
        if(!j.getString("error").isEmpty())put(panel,text(j.getString("error"),13,0xffac3f39,false),6,false);
        LinearLayout buttons=row(false);
        if(state.equals("pending")){
            put(buttons,button("拒绝",false,()->action("reject",id)),0,true);put(buttons,button("接收",true,()->action("accept",id)),8,true);
        }else if(state.equals("paused")||state.equals("done")){
            if(send&&state.equals("done"))cleanup(new File(path));
            boolean delete=!send||state.equals("paused");
            put(buttons,button(delete?"删除":"移除记录",false,()->{
                Task remove=()->{
                    if(!send&&!path.isEmpty()){File f=new File(path);if(f.exists()&&!f.delete())throw new IOException("删除失败");}
                    action("forget",id);if(send)cleanup(new File(path));
                };
                if(delete)new AlertDialog.Builder(this).setMessage("删除该任务及应用内文件？已导出的副本会保留。").setNegativeButton("取消",null).setPositiveButton("删除",(d,w)->{try{remove.run();}catch(Exception e){show(e);}}).show();
                else remove.run();
            }),0,true);
            if(send&&state.equals("paused"))put(buttons,button(twin?"继续发送":"重新发送",true,()->action("retry",id)),8,true);
            if(!send&&state.equals("done"))put(buttons,button("另存为",true,()->{
                exportPath=path;startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE,name),2);
            }),8,true);
        }else if(!state.equals("verifying"))put(buttons,button("暂停",false,()->action("pause",id)),0,true);
        if(buttons.getChildCount()>0)put(panel,buttons,10,false);
    }
    void refresh()throws Exception{
        JSONObject state=call("state");String warning=state.getJSONArray("warnings").join(" · ").replace("\"","");
        status.setText(warning);status.setVisibility(warning.isEmpty()?View.GONE:View.VISIBLE);
        JSONArray peers=state.getJSONArray("peers");
        if(!lastDevices.equals(peers.toString())){
            lastDevices=peers.toString();devices.removeAllViews();
            if(peers.length()==0)put(devices,text("正在查找附近设备…",13,SUB,false),0,false);
            for(int i=0;i<peers.length();i++){
                JSONObject p=peers.getJSONObject(i);String protocol=p.getString("protocol"),address=p.getString("addr");
                put(devices,button(p.getString("alias")+" · "+(protocol.equals("ls")?"LocalSend":"BIShare")+" · "+address,false,()->{
                    select(protocol);addr.setText(address);
                }),i==0?0:8,false);
            }
        }
        JSONArray jobs=state.getJSONArray("jobs");
        if(lastQueue.equals(jobs.toString()))return;
        lastQueue=jobs.toString();queue.removeAllViews();total.setText(jobs.length()+" 项");
        if(jobs.length()==0){
            LinearLayout empty=card(queue);TextView msg=text("收到的请求和传输进度会显示在这里",14,SUB,false);
            msg.setGravity(Gravity.CENTER);msg.setPadding(0,dp(20),0,dp(20));put(empty,msg,0,false);
        }
        for(int i=0;i<jobs.length();i++)job(jobs.getJSONObject(i));
    }
    static void copy(InputStream in,OutputStream out)throws IOException{
        if(in==null||out==null)throw new IOException("文件不可用");
        byte[] buf=new byte[256*1024];int n;while((n=in.read(buf))!=-1)out.write(buf,0,n);out.flush();
    }
    @Override protected void onActivityResult(int code,int result,Intent data){
        super.onActivityResult(code,result,data);
        if(result!=RESULT_OK||data==null||data.getData()==null)return;
        final Uri uri=data.getData();final String path=exportPath,peer=target,proto=route;
        pick.setEnabled(false);pick.setText(code==1?"正在准备文件…":"正在保存文件…");
        new Thread(()->{
            File temp=null;
            try{
                if(code==2){
                    try(InputStream in=new FileInputStream(path);OutputStream out=getContentResolver().openOutputStream(uri)){copy(in,out);}
                    runOnUiThread(()->toast("已保存"));
                }else if(code==1){
                    String name="file.bin";
                    try(Cursor c=getContentResolver().query(uri,new String[]{OpenableColumns.DISPLAY_NAME},null,null,null)){
                        if(c!=null&&c.moveToFirst())name=c.getString(0);
                    }
                    if(name==null||name.isEmpty()||name.contains("/")||name.contains("\\")||name.equals(".")||name.equals(".."))throw new IOException("文件名无效");
                    File dir=new File(getFilesDir(),"send/"+UUID.randomUUID());
                    if(!dir.mkdirs())throw new IOException("无法创建暂存目录");
                    temp=new File(dir,name);
                    try(InputStream in=getContentResolver().openInputStream(uri);FileOutputStream out=new FileOutputStream(temp)){
                        copy(in,out);out.getFD().sync();
                    }
                    call("send","protocol",proto,"addr",peer,"path",temp.getAbsolutePath());
                }
            }catch(Exception e){
                final File failed=temp;runOnUiThread(()->{if(failed!=null)cleanup(failed);show(e);});
            }finally{runOnUiThread(()->{pick.setEnabled(true);pick.setText("选择文件并发送   →");});}
        }).start();
    }
}

using System;
using System.IO;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using System.Runtime.InteropServices;
using System.Web.Script.Serialization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Markup;
using System.Windows.Threading;
using Microsoft.Win32;
using Json = System.Collections.Generic.Dictionary<string,object>;

class TwinSend {
    [DllImport("twinsend.dll", CallingConvention=CallingConvention.Cdecl)]
    static extern IntPtr twin_call(byte[] input);
    [DllImport("twinsend.dll", CallingConvention=CallingConvention.Cdecl)]
    static extern void twin_free(IntPtr result);
    static readonly JavaScriptSerializer serializer = new JavaScriptSerializer { MaxJsonLength = 16777216 };
    static Json Call(object command) {
        var p = twin_call(Encoding.UTF8.GetBytes(serializer.Serialize(command)+"\0"));
        if (p==IntPtr.Zero) throw new Exception("无法连接传输引擎");
        try {
            int n=0; while(Marshal.ReadByte(p,n)!=0)n++;
            var bytes=new byte[n]; Marshal.Copy(p,bytes,0,n);
            var v=(Json)serializer.DeserializeObject(Encoding.UTF8.GetString(bytes));
            if(v.ContainsKey("error"))throw new Exception((string)v["error"]);
            return v;
        } finally { twin_free(p); }
    }
    const string View=@"<Window xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'
        Title='TwinSend' Background='#F5F5FC' Foreground='#1F2140' FontFamily='Microsoft YaHei UI'
        Width='810' Height='690' MinWidth='660' MinHeight='525' WindowStartupLocation='CenterScreen' AllowDrop='True'>
      <Window.Resources>
        <Style TargetType='Button'>
          <Setter Property='Foreground' Value='#4A40BA'/><Setter Property='FontWeight' Value='SemiBold'/>
          <Setter Property='Background' Value='#EFEDFF'/><Setter Property='Padding' Value='14,9'/>
          <Setter Property='Margin' Value='4,2'/><Setter Property='FontSize' Value='13'/>
          <Setter Property='Cursor' Value='Hand'/><Setter Property='Template'><Setter.Value>
           <ControlTemplate TargetType='Button'>
             <Border CornerRadius='9' Name='bg' Background='{TemplateBinding Background}' Padding='{TemplateBinding Padding}'>
               <ContentPresenter HorizontalAlignment='Center' VerticalAlignment='Center'/>
             </Border>
             <ControlTemplate.Triggers>
               <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='bg' Property='Opacity' Value='0.82'/></Trigger>
               <Trigger Property='IsPressed' Value='True'><Setter TargetName='bg' Property='Opacity' Value='0.65'/></Trigger>
               <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='bg' Property='BorderBrush' Value='#202154'/><Setter TargetName='bg' Property='BorderThickness' Value='2'/></Trigger>
             </ControlTemplate.Triggers>
           </ControlTemplate></Setter.Value></Setter>
        </Style>
      </Window.Resources>
      <DockPanel Margin='26,22,26,20'>
        <DockPanel DockPanel.Dock='Top' Margin='0,0,0,18'>
          <Border Background='#6355E6' CornerRadius='13' Width='44' Height='44' DockPanel.Dock='Left'>
            <Path Data='M 3,8 L 25,8 L 19,2 M 27,19 L 5,19 L 11,25' Stroke='White' StrokeThickness='2.8' StrokeLineJoin='Round' StrokeStartLineCap='Round' StrokeEndLineCap='Round' VerticalAlignment='Center' HorizontalAlignment='Center'/>
          </Border>
          <Button Name='Folder' DockPanel.Dock='Right' Content='打开收件箱' Background='White' VerticalAlignment='Center'/>
          <StackPanel Margin='12,0'>
            <TextBlock Text='TwinSend' FontFamily='Segoe UI' FontSize='23' FontWeight='Bold'/>
            <TextBlock Name='Device' Foreground='#5D607E' TextTrimming='CharacterEllipsis'/>
          </StackPanel>
        </DockPanel>
        <Border DockPanel.Dock='Top' Background='White' CornerRadius='18' Padding='22,18'>
          <StackPanel>
            <DockPanel><TextBlock Text='发送文件' FontSize='18' FontWeight='Bold'/><TextBlock Text='选择附近设备，或输入对方地址' Foreground='#666884' VerticalAlignment='Center' HorizontalAlignment='Right'/></DockPanel>
            <WrapPanel Name='Peers' Margin='-4,10,0,8'/>
            <DockPanel>
              <ComboBox Name='Mode' Width='180' SelectedIndex='0' FontSize='14' VerticalContentAlignment='Center' Padding='10,7' BorderThickness='0' Background='#F5F5FC'>
                <ComboBoxItem Content='TwinSend / BIShare'/><ComboBoxItem Content='LocalSend'/>
              </ComboBox>
              <Button DockPanel.Dock='Right' Name='Pick' Foreground='White' Background='#5D50D9' Content='选择文件  →' Padding='22,12' Margin='10,0,0,0'/>
              <Border Background='#F5F5FC' CornerRadius='8' Margin='10,0,0,0' Padding='10,0'>
                <Grid><TextBlock Name='Hint' Text='对方 IP 或 IP:端口' Foreground='#747590' FontSize='14' VerticalAlignment='Center' IsHitTestVisible='False'/>
                  <TextBox Name='Address' FontSize='15' VerticalContentAlignment='Center' BorderThickness='0' Background='Transparent'/></Grid>
              </Border>
            </DockPanel>
            <TextBlock Name='Help' FontSize='12' TextWrapping='Wrap' Foreground='#646580' Margin='0,11,0,0'/>
          </StackPanel>
        </Border>
        <TextBlock DockPanel.Dock='Top' Name='Warning' Foreground='#AE3B36' TextWrapping='Wrap' Margin='2,9,2,0'/>
        <DockPanel DockPanel.Dock='Top' Margin='1,9,1,12'>
          <TextBlock Text='传输记录' FontSize='18' FontWeight='Bold'/>
          <TextBlock Name='Count' HorizontalAlignment='Right' VerticalAlignment='Center' Foreground='#636480'/>
        </DockPanel>
        <ScrollViewer VerticalScrollBarVisibility='Auto'><StackPanel Name='Queue'/></ScrollViewer>
      </DockPanel>
    </Window>";
    Window win=(Window)XamlReader.Parse(View);
    T Find<T>(string name) where T:class {return win.FindName(name) as T;}
    TextBox address; ComboBox mode;
    string inbox,lastPeers="",lastJobs="",error="";
    DateTime errorUntil;
    static Brush Paint(string hex){return (Brush)new BrushConverter().ConvertFromString(hex);}
    static TextBlock Label(string s,int size,string c,bool bold=false){
        return new TextBlock{Text=s,FontSize=size,Foreground=Paint(c),FontWeight=bold?FontWeights.SemiBold:FontWeights.Normal,TextWrapping=TextWrapping.Wrap,Margin=new Thickness(0,2,5,2)};
    }
    static string Size(long n){string[] u={"B","KiB","MiB","GiB","TiB"};int k=0;double v=n;while(v>=1024&&k<4){v/=1024;k++;}return v.ToString("0.#")+" "+u[k];}
    void Warn(Exception e){error=e.Message;errorUntil=DateTime.Now.AddSeconds(8);Find<TextBlock>("Warning").Text=error;}
    Button ActionButton(string text,Action action,bool primary=false) {
        var b=new Button{Content=text};
        if(primary){b.Background=Paint("#5D50D9");b.Foreground=Brushes.White;}
        b.Click+=(s,e)=>{try{action();Refresh();}catch(Exception x){Warn(x);}};return b;
    }
    void AddFile(string path){
        Call(new{op="send",protocol=mode.SelectedIndex==0?"bi":"ls",addr=address.Text,path=path});
        Refresh();
    }
    void UpdateHint(){
        Find<TextBlock>("Help").Text=mode.SelectedIndex==0?
          "两端使用 TwinSend 时可跨重启续传。默认端口 58317，也可将文件拖入窗口。":
          "LocalSend 使用 HTTPS。默认端口 53317，发送到另一台 TwinSend 请用 53318。中断后从头重发。";
    }
    void DrawJob(StackPanel queue,Json job) {
        string state=(string)job["state"],id=(string)job["id"];bool send=(bool)job["send"],bi=(string)job["protocol"]=="bi";
        long done=Convert.ToInt64(job["done"]),size=Convert.ToInt64(job["size"]),resumed=Convert.ToInt64(job["resumed"]);
        string desc=state=="pending"?"等待确认":state=="hashing"?"计算校验值":state=="sending"?"发送中":state=="receiving"?"接收中":state=="verifying"?"校验中":state=="done"?"已完成":send?"已暂停":"等待对方重新发送";
        var panel=new DockPanel(); var actions=new StackPanel{Orientation=Orientation.Horizontal,VerticalAlignment=VerticalAlignment.Center};
        DockPanel.SetDock(actions,Dock.Right);panel.Children.Add(actions);
        Action<string,string,bool> add=(op,text,primary)=>actions.Children.Add(ActionButton(text,()=>Call(new{op=op,id=id}),primary));
        if(state=="pending"){add("reject","拒绝",false);add("accept","接收",true);}
        else if(state=="paused"||state=="done"){
            if(state=="paused"&&send)add("retry",bi?"继续发送":"重新发送",true);
            if(state=="paused"&&!send&&done>0)actions.Children.Add(ActionButton("丢弃断点",()=>{if(MessageBox.Show(win,"删除未完成的数据？","TwinSend",MessageBoxButton.YesNo)==MessageBoxResult.Yes)Call(new{op="forget",id=id});}));
            else add("forget","移除记录",false);
        }else if(state!="verifying")add("pause","暂停",false);
        var info=new StackPanel();panel.Children.Add(info);
        info.Children.Add(Label((send?"↑  ":"↓  ")+job["name"],15,"#232542",true));
        info.Children.Add(Label(job["peer"]+"   ·   "+(bi?"BIShare":"LocalSend")+"   ·   "+desc+"   "+Size(done)+" / "+Size(size)+(resumed>0?"   ·   从 "+Size(resumed)+" 续传":""),12,state=="done"?"#156A53":"#606082"));
        if(state=="receiving"||state=="sending"||state=="paused")
            info.Children.Add(new ProgressBar{Height=5,Maximum=Math.Max(1,size),Value=done,BorderThickness=new Thickness(0),Foreground=Paint("#6656E3"),Background=Paint("#EAE8FA"),Margin=new Thickness(0,7,12,3)});
        if((string)job["error"]!="")info.Children.Add(Label((string)job["error"],12,"#AB3E42"));
        queue.Children.Add(new Border{Child=panel,Background=Brushes.White,CornerRadius=new CornerRadius(14),Padding=new Thickness(18,13,14,13),Margin=new Thickness(0,0,0,9)});
    }
    void Refresh(){
        var data=Call(new{op="state"});
        Find<TextBlock>("Warning").Text=DateTime.Now<errorUntil?error:String.Join(" · ",(object[])data["warnings"]);
        var peers=(object[])data["peers"];string p=serializer.Serialize(peers);
        if(p!=lastPeers){
            var panel=Find<WrapPanel>("Peers");panel.Children.Clear();lastPeers=p;
            foreach(Json peer in peers.Take(6)){
                string addr=(string)peer["addr"];bool ls=(string)peer["protocol"]=="ls";
                string alias=peer["alias"].ToString();
                if(alias.Length>24)alias=alias.Substring(0,23)+"…";
                var b=ActionButton(alias+"  ·  "+(ls?"LocalSend":"BIShare")+"  ·  "+addr,()=>{address.Text=addr;mode.SelectedIndex=ls?1:0;});
                b.ToolTip=addr;panel.Children.Add(b);
            }
            if(peers.Length==0)panel.Children.Add(Label("  正在查找附近设备…",13,"#656886"));
        }
        var jobs=(object[])data["jobs"];string j=serializer.Serialize(jobs);
        if(j==lastJobs)return;
        lastJobs=j;
        var q=Find<StackPanel>("Queue");q.Children.Clear();
        Find<TextBlock>("Count").Text=jobs.Length+" 项";
        if(jobs.Length==0) {
            var empty=new StackPanel{HorizontalAlignment=HorizontalAlignment.Center,Margin=new Thickness(0,35,0,35)};
            empty.Children.Add(new System.Windows.Shapes.Path{Data=Geometry.Parse("M 0,25 L 9,7 L 18,7 M 34,7 L 43,7 L 52,25 L 52,39 Q 52,44 47,44 L 5,44 Q 0,44 0,39 L 0,25 L 16,25 L 20,31 L 32,31 L 36,25 L 52,25 M 26,0 L 26,20 M 19,13 L 26,20 L 33,13"),Stroke=Paint("#7168D9"),StrokeThickness=2.7,StrokeLineJoin=PenLineJoin.Round,HorizontalAlignment=HorizontalAlignment.Center,Margin=new Thickness(0,0,0,12)});
            empty.Children.Add(Label("收到的请求和传输进度会显示在这里",14,"#60627E"));
            q.Children.Add(new Border{Background=Brushes.White,CornerRadius=new CornerRadius(16),Child=empty});
        }else foreach(Json job in jobs)DrawJob(q,job);
    }
    void Run(){
        string root=Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        inbox=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),"Downloads","TwinSend");
        var state=Call(new{op="init",data=Path.Combine(root,"TwinSend"),inbox=inbox,alias="Windows · "+Environment.MachineName});
        var ipsAll=((object[])state["ips"]).Select(x=>x.ToString()).OrderByDescending(x=>x.StartsWith("192.168.")).ThenByDescending(x=>x.StartsWith("10.")).ToArray();
        string ips=ipsAll.Length==0?"暂无局域网地址":ipsAll[0];
        Find<TextBlock>("Device").Text=state["alias"]+"   ·   "+ips+"   ·   58317 / 53318";
        Find<TextBlock>("Device").ToolTip=String.Join(" / ",ipsAll);
        address=Find<TextBox>("Address");mode=Find<ComboBox>("Mode");
        address.TextChanged+=(s,e)=>Find<TextBlock>("Hint").Visibility=address.Text.Length==0?Visibility.Visible:Visibility.Hidden;
        mode.SelectionChanged+=(s,e)=>UpdateHint();UpdateHint();
        Find<Button>("Folder").Click+=(s,e)=>System.Diagnostics.Process.Start("explorer.exe","\""+inbox+"\"");
        Find<Button>("Pick").Click+=(s,e)=>{try{
            if(String.IsNullOrWhiteSpace(address.Text)){address.Focus();throw new Exception("先选择设备或输入对方地址");}
            var picker=new OpenFileDialog{Title="选择要发送的文件"};
            if(picker.ShowDialog(win)==true)AddFile(picker.FileName);
        }catch(Exception x){Warn(x);}};
        win.Drop+=(s,e)=>{try{if(e.Data.GetDataPresent(DataFormats.FileDrop)){var a=(string[])e.Data.GetData(DataFormats.FileDrop);if(a.Length!=1)throw new Exception("请每次拖入一个文件");AddFile(a[0]);}}catch(Exception x){Warn(x);}};
        var timer=new DispatcherTimer{Interval=TimeSpan.FromMilliseconds(400)};
        timer.Tick+=(s,e)=>{try{Refresh();}catch(Exception x){Warn(x);}};timer.Start();Refresh();
        new Application().Run(win);
    }
    [STAThread] public static void Main(){
        bool owns;
        using(var mutex=new System.Threading.Mutex(true,"Local\\TwinSend.wpf",out owns)){
            if(!owns){MessageBox.Show("TwinSend 已在运行");return;}
            try{new TwinSend().Run();}catch(Exception e){MessageBox.Show(e.GetBaseException().Message,"TwinSend");Environment.ExitCode=1;}
        }
    }
}
